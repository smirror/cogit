# Find an object across many packs

A per-pack index can tell you where an ID lives **inside one pack**. With P packs, which index should you open? A naive search lists and probes up to P separate indexes. Git can instead keep one sorted map of IDs to `(pack number, offset)`. The [multi-pack index](https://git-scm.com/docs/multi-pack-index) is a derived hint, not a replacement for objects or individual indexes.

## Compare the two levels

Use an empty disposable directory with an identity. `pack` leaves existing copies in place. The second pack therefore repeats IDs from the first. Count the pack indexes before collection, then compare the first commit’s bytes afterward. The [lookup trace](#trace-the-lookup) explains why duplicate copies need only one row; the shell example does not count rows.

```sh
cogit init
printf alpha >a
cogit track a
first=$(cogit save one)
cogit pack
cogit multi-pack-index write
cogit commit-graph write --split --changed-paths
printf beta >a
cogit save two
cogit pack
cogit commit-graph write --split --changed-paths
set -- .cogit/objects/pack/*.idx
test "$#" -eq 2
cogit multi-pack-index verify
g() { git --git-dir=.cogit --work-tree=. "$@"; }
g multi-pack-index verify
test "$(cogit rev-parse 'HEAD@{1}')" = "$first"
cogit reflog expire HEAD --expire 0 --dry-run
cogit gc --apply
cogit multi-pack-index verify
g multi-pack-index verify
g commit-graph verify
cogit cat-file -p "$first" >actual
g cat-file -p "$first" >oracle
cmp actual oracle
```

The collection above is deliberately confined to this new repository. A log still points to the first commit. Neither a pack nor a multi-pack index decides which objects survive. Back up the entire repository, stop all writers, and read [the GC precautions](internals-gc.md) before any maintenance. Do not delete loose copies in your own repository to force a pack lookup.

## Trace the lookup

1. [Decode the chunks](../src/pack/midx/format.rs) in `objects/pack/multi-pack-index`. Version 1 uses `PNAM` for sorted, NUL-delimited `.idx` names with padding, `OIDF` for 256 cumulative counts, `OIDL` for sorted unique IDs and `OOFF` for a pair of 32-bit words per ID. An indirect offset can refer to the optional 64-bit `LOFF` table. The writer's pack-size bound keeps its offsets direct.
2. [Find a candidate](../src/pack/midx.rs). The first ID byte narrows the range for binary search. Two packs can store the same ID. cogit writes the first location in lexical pack order; a Git writer may choose another valid copy. Only the ID, not a particular physical location, is stable across repacks.
3. [Read the selected pair](../src/pack/read.rs). Check the location against the pack index, decode the object, follow its deltas and verify the reconstructed ID. [The store](../src/object/store.rs) always tries loose data first. Corrupt loose data is an error. An absent, malformed, stale or unusable MIDX hint falls back to ordinary pack lookup. A successful hit proves nothing about unrelated packs. Explicit `verify` checks **all** pairs and compares the complete ID set and locations.
4. [Publish](../src/pack/midx/lock.rs) by staging under the sibling lock, comparing the source inventory again and renaming. `pack` refreshes an existing supported index; only an explicit `write` opts in or rebuilds a damaged supported file. An interrupted refresh may leave a stale hint: inspect the pairs, then rebuild from validated inputs. [GC](../src/gc/publish.rs) rebuilds the index on the isolated surviving store before exchange. It refuses to silently discard an existing index if no objects would remain.

## Measure the cost

Run `cargo test --locked --test midx` for [native Git fixtures](../tests/midx.rs), duplicate choices, damaged offsets, stale hints, locks and GC. Then build and measure from the source root:

```sh
cargo build --release --locked
python3 -B scripts/lab_midx.py target/release/cogit
```

[The experiment](../scripts/lab_midx.py) constructs 64 single-object packs and checks them before removing **only its own generated** loose copies. Two separate copies serve the last pack in name order. With two warmups and twelve alternating release CLI trials on macOS, the 6,108-byte MIDX changed median wall time from 8.49 to 7.35 ms. This is a favorable lookup, not a guarantee: process startup is included and every process must read the index again.

For U unique IDs, initial decode takes O(U + pack-name bytes) time and memory. A reused store caches the decoded hint, not objects or file handles; the repository [keeps verified packs](internals-pack.md#limits-and-cost) for the rest of the command. Search costs O(log U) comparisons plus the selected pair's validation and decompression I/O. A miss can still scan all P pairs. A rebuild scans all packed occurrences, including duplicates, verifies their data and inserts into an ordered map in O(log U) time per occurrence. Limits include 1,024 packs, 500,000 total rows, bounded object and delta work, and a single MIDX v1 file without bitmap extensions or incremental chains.
