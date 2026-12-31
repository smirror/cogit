# Two caches, two different questions

Read [the record codec](../src/index.rs), [the worktree reader](../src/work.rs) and [the cache algorithms](../src/index/cache.rs) in that order. `Tracked` describes logical content; a `Record` adds the physical hints. Timestamps and optimization flags do **not** become part of a commit or change the meaning of an old operation journal.

## Is the file still the indexed version?

A simple status implementation opens each file, reads its bytes and hashes its Git blob. For N paths and B bytes this consumes O(B) content I/O even in a clean tree. Git's first 40 entry bytes include ctime and mtime pairs, device, inode, mode, owner, group and size, ten big-endian words. A match can spare the read. But a same-size overwrite between two clock ticks might also match. This is the racy Git problem.

Run these commands in a fresh, initialized disposable CoGit repository with a configured identity:

```sh
mkdir left right
printf old >left/a
printf two >right/b
cogit track .
cogit save start
cogit update-index --stats
cogit update-index --refresh
cogit ls-files --debug
test "$(cogit ls-files --debug)" = "$(git --git-dir=.cogit --work-tree=. ls-files --debug)"
cogit update-index --stats
```

`refresh` verifies the blob and mode between two metadata samples. Only that operation writes `.cogit/index-stat.checksum`, a 20- or 32-byte receipt for the exact index (including any shared base ID). If missing, mismatched or malformed, no stat hit is allowed. Even perfectly fresh native Git stat data might describe CRLF bytes whose staged blob has been normalized to LF. cogit compares raw bytes, so it cannot silently inherit those assumptions. An index rewrite, including a change to an optional extension, can cost a new refresh. A mismatch refuses the update instead of marking a dirty path clean. `scan` uses descriptor-relative no-follow opens, compares the full tuple, and requires the file's ctime and mtime to predate the **second** in which the index was written. Missing precision or a timestamp in the racy window forces a read; the second stats call may correctly report no hits. This is more conservative than relying on nanosecond mtimes alone. No metadata cache can defend against a forged filesystem or arbitrary replacement of the index with a fabricated matching tuple. Saving and destructive operations still read actual working content. There is no trusted process-global cache.

A rewrite can advance the index timestamp without reading every working file. Before reusing an entry, CoGit clears cached stat fields when its mtime is at or after the old index's timestamp (whole seconds). Otherwise Git could trust a same-size edit that was previously too close to the index write to trust. This applies to entries inherited from a shared index as well.

`status` still walks paths and validates HEAD; its work is not just the hits and misses above. Ordered maps and records cost O(N) space, construction costs up to O(N log N) for bounded paths. A hit saves payload bytes, not the metadata lookup. The explicit scan counters exclude object and index reads.

## Can we reuse an index subtree?

Continue in the same repository. Unlike the stat check above, `write-tree` reads the index, not your working edits. Without a cache it serializes every directory every time. Git stores a `TREE` extension: component name, NUL, decimal entry count, space, decimal child count, LF, a 20- or 32-byte ID, then the children recursively. A negative count (`-1`) means **no ID follows**. Children may still have valid IDs. A child lookup uses length then name bytes, not the tree object's directory-aware sort order.

```sh
cogit write-tree --stats
cogit write-tree --stats
printf new >left/a
cogit pick left/a
cogit write-tree --stats
git --git-dir=.cogit --work-tree=. write-tree
```

The second call should reuse all three directories. Editing `left/a` invalidates `left` and the root, not `right`. Compare the root ID printed by the last two commands. Unlike the operation-scoped HEAD shortcut in [save](save-cost.md), this persists across CLI processes and concerns the **index**, which might differ from HEAD. It does not trust a cached root in isolation. `directory` reconstructs the expected tuples from index entries, reads all referenced blobs, and checks the alleged tree before skipping serialization and publication. Damaged hints are rebuilt; invalid authoritative objects still fail. We omit persisted counts for intent-to-add and split output rather than assign ambiguous ranges. The walk still visits the full index and reads cached trees; storage for valid nodes is O(directories), not O(commits).

## How does index v4 compress paths?

Many adjacent byte-sorted paths repeat the same directory names. A v2/v3 record stores the entire path and pads the record to a multiple of eight bytes. Git's [v4 format](https://git-scm.com/docs/gitformat-index) replaces that part with **bytes to remove from the previous name**, a literal suffix and a NUL. No padding follows. For `src/lib/a.rs` → `src/lib/b.rs`, remove four bytes and append `b.rs`. A second stage for the same name needs only `00 00`. Length flags still describe the **full** reconstructed name, capped at 4095. Never slice by Unicode characters.

Trace [the path codec](../src/index/names.rs) and [the offset integer](../src/offset.rs). The integer is shared with [OFS_DELTA](internals-pack.md), not the little-endian sizes inside a delta program. `7f` means 127; `80 00` means 128 because continuation adds one before the next left shift. The first record strips zero bytes from an empty name. In a split index, this rule starts again in each physical file, **before** overlay expansion.

Continue in the same disposable repository. Change the representation twice and verify that the selected snapshot did not change:

```sh
mkdir -p src/lib
printf A >src/lib/a.rs
printf B >src/lib/b.rs
cogit add src/lib/a.rs src/lib/b.rs
before=$(cogit write-tree)
cogit update-index --index-version=4
test "$(cogit update-index --show-index-version)" = 4
cogit ls-files -tsz >entries
git --git-dir=.cogit --work-tree=. ls-files -tsz >oracle
cmp entries oracle
test "$before" = "$(git --git-dir=.cogit --work-tree=. write-tree)"
cogit update-index --index-version=2
test "$before" = "$(cogit write-tree)"
```

Ordinary cogit updates retain v4; choosing the padded layout lets Git and cogit select v2 or v3 according to extended flags. Existing operation records continue to use padded, self-contained snapshots. Conversion holds the workspace and index locks and refuses to drop unknown optional extensions. The reader rejects overlong strips, truncated integers, unsafe names and bad lengths. cogit limits expanded v4 names to 128 MiB per physical index to bound amplification. The collector uses the same decoder so it cannot mistake the first offset byte for the end of a path.

Compression reduces bytes on disk, not the expanded in-memory map. Reading names costs O(total expanded name bytes) and requires the preceding name; arbitrary entry offsets are not independent starting points. In the [release lab](../scripts/lab_index.py), an index containing just `x` grew from 96 to 97 bytes. With 1,000 generated paths sharing directory prefixes, v2 used 112,032 bytes and v4 used 68,363 (39% less). The seven warm `ls-files -s -z` process medians were 4.10 and 4.72 ms, respectively. No speedup was observed: both runs reconstruct and print every full name, and startup is included. The lab compares the encoded files and listings against Git. Raw data: `target/index-v4/measure.jsonl`.

## Measure and falsify

Run `cargo test --locked --test index_v4` for Git-produced files, non-UTF-8 names, multi-byte offsets, conflicts, split/sparse updates, collection and malformed records. Run `cargo test --locked --test index_cache` for racy and non-racy timestamps, a same-size edit with restored mtime, chmod, native Git updates, a wrong but checksummed tree ID, malformed optional data and a corrupt unrelated blob. Then `cargo build --release --locked` and `python3 -B scripts/lab_index.py target/release/cogit`. The [fixture](../scripts/lab_index.py) moves **only its disposable index's** timestamp forward to test the non-racy branch without waiting. It does not model normal hit rates.

On the [reference machine](internals.md) with 200 files of 32 KiB, six warm CLI samples after the first gave median scan time 14.34 ms hashing 6,553,600 bytes vs 12.58 ms reading zero worktree payload bytes, including the receipt check. First tree construction (18.82 ms, including index publication) built 11 trees; repeated construction (13.44 ms median) reused 11, built zero, and still checked 200 blobs. These phases differ; do not attribute all elapsed differences to serialization. Index size after caching: 15,548 bytes. Raw observations: `target/internals/cache-final.jsonl`; `cache.jsonl` is the earlier run before the foreign-index safeguard.
