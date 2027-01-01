# Pack the bytes without changing their IDs

[Implementation labs](internals.md) · [Loose objects](objects.md) · [Git pack format](https://git-scm.com/docs/gitformat-pack) · [Git pack-objects](https://git-scm.com/docs/git-pack-objects)

A one-byte edit to a 128 KiB blob changes its ID. Storing both versions loose is simple: the ID gives a path, and each file has its own compressed stream. But the compressor cannot refer to bytes in the other file. Concatenating those streams saves directory entries, not much payload. Compressing the entire history as one stream makes reading the last object expensive.

Git instead compresses each **body or delta program** separately and records where each stream starts. A delta may say “copy 20,000 bytes from the base, insert one byte, copy the remainder.” The result has exactly the same ID as the loose version. There is no filename, branch or history direction in a delta. Each base must be available before its dependent object can be reconstructed.

## Follow one object

1. The [store](../src/object/store.rs) tries the loose path first. Only a missing path permits pack lookup. A bad checksum, noncanonical header, symlink or wrong ID never becomes a successful lookup via another copy.
2. The [index reader](../src/pack/index.rs) checks the v2 signature, repository-hash trailer, table sizes, 256 cumulative first-byte counts and strictly increasing IDs. Git can narrow a search with the fanout table. Cogit validates the entire index, then binary searches the sorted IDs. A row gives a CRC32 and a big-endian offset; a high bit selects a slot in the 64-bit offset table. A miss skips the associated pack.
3. The [pack reader](../src/pack/read.rs) checks `PACK`, version 2, count and the digest of everything before the trailer against **both** files. Sorting row numbers by offset gives the precise end of every entry. The CRC covers the whole entry, including its header and any base reference. Inflation must reach zlib stream end at that boundary, with exactly the declared length.
4. A plain entry is a commit, tree, blob or annotated tag. For an OFS delta, subtract the encoded backward distance from the entry start. For a REF delta, look up the 20- or 32-byte ID **in this pack**, even when the base is later in the file. Detect cycles and cap depth before inflating. The size in a delta's entry header counts **instructions**, not reconstructed bytes.
5. The [delta interpreter](../src/pack/delta.rs) checks base and result sizes. A low opcode inserts 1–127 literal bytes; zero is invalid. A high opcode selects up to four little-endian offset bytes and three length bytes. A zero copy length means 65,536. Copies must stay inside the base and every instruction must fit the declared output. Verify `hash(type + " " + decimal-size + NUL + body)` at **every** link. Typed reads then parse the payload; packing uses verified raw frames so it never rewrites tag messages or signatures.

## Write a pair, not a cleanup policy

`cogit pack` writes `.cogit/objects/pack/pack-<pack checksum>.{pack,idx}` alongside **all** existing objects, including unreferenced ones. It does not move refs, delete files or reclaim disk space. The [writer](../src/pack/write.rs) keeps one recent plain base per type. It indexes aligned 16-byte blocks in a bounded table, slides over the target one byte at a time on misses, compares actual bytes and extends each match. It emits an OFS delta only if the compressed instructions plus header and distance beat the compressed plain entry. Insertions need not preserve alignment. Git's sliding candidate window can find better bases; cogit's writer trades that opportunity for depth-one chains and bounded memory.

The [pack API](../src/pack.rs) separates selection from storage. `loose_ids(repo)` enumerates paths; `packed_ids(repo)` verifies every packed copy and returns the union of IDs. With the workspace guard held, pass `repack(repo, &ids)` a `BTreeSet<ObjectId>`. It resolves omitted bases from the sources, builds a self-contained replacement, verifies the exact requested set in memory and returns the pack checksum as an `ObjectId`. It never decides what is reachable. An existing destination must match byte for byte. Publication syncs temporary files and installs the pack before its index without overwriting either. The two publications are **not** a single atomic operation: interruption can leave an orphan, which is reported rather than silently skipped.

## Read a pack report

The index orders objects by ID. The pack orders them by **byte offset**. To see why the distinction matters, run this in a fresh, initialized disposable cogit repository with the release CLI on PATH. Use Python 3.9 or newer for `randbytes`. No commit or identity is needed.

```sh
python3 -c 'import random,sys; sys.stdout.buffer.write(random.Random(1).randbytes(8192))' >sample
cogit hash-object -w sample
printf change >>sample
cogit hash-object -w sample
cogit pack
set -- .cogit/objects/pack/*.idx
cogit verify-pack -v "$1" >report
git --git-dir=.cogit verify-pack -v "$1" >oracle
cmp report oracle
cat report
delta=$(awk 'NF == 7 && $2 == "blob" {print $1}' report)
test -n "$delta"
cogit cat-file -s "$delta"
```

Each object row reads `ID type size packed-bytes offset [depth base-ID]`. Start at offset 12, immediately after `PACK`, the version and the object count. Add each row's packed byte count to find the next offset. The last entry ends 20 bytes before EOF in this SHA-1 example (32 for SHA-256), where the trailer begins. The packed byte count includes the entry header, any base locator and the compressed stream.

**Why is `size` so small for one of these blobs?** For a plain object it counts uncompressed body bytes; for a delta it counts the uncompressed *instructions*, not the reconstructed blob. `cat-file -s` shows the latter. The base ID is the immediate parent of the representation, not necessarily the plain object at the bottom of a chain. It says nothing about commit ancestry. Either version may be chosen as a base.

Without `-v`, success is silent. Omit the path to verify all local pairs in filename order, or pass one `.idx` or `.pack` in this repository's pack directory. Unlike Git, cogit requires a local repository and refuses an empty pack directory, symlinks or unmatched pairs. The [reporter](../src/pack/read.rs) uses the same bounded chain resolution as normal reads, not the loose object store. It retains the offset permutation already used to check entry boundaries, counts depths, and buffers output until **every** selected object verifies. This costs O(number of entries) extra space for verbose output. A corrupt last entry cannot produce a misleading partial success. Verification checks representation and object identity, not reachability; see [check](check.md) for the latter.

## Reproduce the comparison

From the source root with Rust, Git and Python 3 on macOS or Linux:

```sh
cargo test --locked --test pack
cargo build --release --locked
python3 -B scripts/lab_pack.py target/release/cogit
```

The [tests](../tests/pack.rs) use disposable repositories. Git runs `index-pack --verify --strict`, regenerates the index independently, and runs `verify-pack -v`. Both CLIs run `cat-file -p` without loose copies. In the reverse direction Git creates REF and OFS deltas and forces the 64-bit offset table on small files. Another test keeps just a delta target, discards the source pair **in the fixture only**, and verifies the new pair with Git. Malformed fixtures recompute outer checksums to test failures inside the streams and delta programs.

The [lab](../scripts/lab_pack.py) makes 32 deterministic 128 KiB blobs with a different 16-byte edit in each. It gives Git and cogit the same loose inputs, compares both verbose reports byte for byte with Git, checks that the entry spans plus header and trailer account for the entire pack, then selects one ID stored as a delta in both. Separate temporary repositories force loose-only or packed-only reads. Each sample starts a fresh `cogit cat-file -p`, writes 131,072 bytes to a file, and checks them outside the timed interval. The lab alternates order and discards one warm-up per case. It isolates HOME and removes the fixture on exit.

### One release run

Apple M4 Pro, macOS arm64, Rust 1.101.0, Git 2.54.0. Each row shows medians of seven warm runs; all readers are cogit. Storage counts file lengths, including the `.idx` for packs, not filesystem allocation. Read bytes count only object-store payload, not config, metadata or startup. `wait4` reports user + system CPU and peak resident memory per process.

| Representation | Stored bytes | Read bytes | Wall ms | CPU ms | Peak RSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Loose | 4,195,680 | 131,115 | 6.11 | 3.08 | 3.52 |
| Cogit pack + index | 136,019 | 136,019 | 6.06 | 3.39 | 3.89 |
| Git pack + index | 134,854 | 134,854 | 5.19 | 3.18 | 3.92 |

Both writers found 31 deltas. The cogit pair is 3.24% of loose storage, but **running `pack` adds those 136,019 bytes** until a separate cleanup. The single cogit write took 83.00 ms elapsed, 71.97 ms CPU and 5.84 MiB peak RSS; Git `pack-objects --threads=1` took 82.43 ms, 26.57 ms and 13.61 MiB. The jobs differ: cogit enumerates the store and verifies the output; Git gets an ID list. OS block counters were zero, not evidence of zero logical I/O. CLI startup and scheduling can hide small read differences; this synthetic near-duplicate workload is not a general compression or speed prediction. Local samples: `target/internals/pack-release.jsonl`.

## Limits and cost

This is a non-thin v2 implementation for [both object formats](internals-hash.md), not transport negotiation. For cross-pack lookup see the [MIDX lab](internals-midx.md). It accepts at most 1,024 pairs, 500,000 IDs, 256 MiB per pack, 128 MiB per body or instruction stream, and 64 delta links. A verification pass has a 2 GiB expansion budget including repeated bases. The writer tries matches only for 16-byte to 8 MiB bodies. The 256 MiB pack cap keeps every output offset in the direct table. Pack paths must be regular files under real directories. Run maintenance in a quiescent repository; native Git does not participate in cogit's workspace guard.

A binary search does not make this reader logarithmic end to end. The first lookup in a command reads and verifies whole indexes and the matching pack, and sorts offsets in O(N log N). [Later lookups](../src/pack/cache.rs) inflate only the selected chain and check its IDs, as long as the device, inode, length and change time of **both** files stay the same. Files changed within the last 100 ms are loaded again on every lookup, because a coarse filesystem clock could hide a rewrite. Damage that leaves this metadata alone is found by the next command, not by the rest of the current one. Retained packs and indexes share a 256 MiB limit; loading one more pack temporarily adds its size, and alternating between packs that do not fit together pays the full cost each time. Nothing is kept between commands. Git can also map windows and cache resolved bases across lookups; cogit resolves the chain again. Repeated full verification can cost more CPU than the original compression saved in I/O.
