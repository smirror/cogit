# A missing file is not always a deletion

A flat checkout writes B bytes for N paths even if you need only one directory. Merely deleting other files is unsafe: a subsequent save could record deletions. Git can describe the whole tree in the index while materializing just a subset. The extended flags word carries `CE_SKIP_WORKTREE` (`0x4000`), independent of the ordinary flags word's `CE_EXTENDED` bit. Inspect the [codec](../src/index.rs), [transition](../src/index/sparse.rs), [status scan](../src/index/cache.rs) and [selection loop](../src/stage.rs).

Start in an empty disposable repository with a configured identity:

```sh
mkdir keep hide
printf A >keep/a
printf B >hide/b
cogit track .
cogit save base
cogit sparse-checkout set keep
test ! -e hide/b
cogit ls-files -t
test "$(cogit ls-files -t)" = "$(git --git-dir=.cogit --work-tree=. ls-files -t)"
printf changed >keep/a
cogit save visible
test "$(git --git-dir=.cogit show HEAD:hide/b)" = B
cogit sparse-checkout disable
cogit update-index --refresh
test "$(cat hide/b)" = B
```

Expect `S hide/b` and `H keep/a`. `set` accepts literal directory names, not Git's complete pattern language; only descendants are included. This implements the on-disk skip flags and file transitions, **not** a sparse directory index, Git configuration or persistent rules for future names. Native Git can read the flags and set them with `update-index --skip-worktree`. A Git command that changes the index can change the selection. Restore a full checkout before switching branches, changing skipped paths or merging. A skipped path present on disk is never a license to overwrite it.

## Publishing safely

Require the saved and indexed versions to agree. Check the whole change set before touching a path. Enumerate directory entries and reject an indexed name that resolves, but not with its exact spelling; otherwise hiding `Keep/a` might silently remove `keep/a` on a case-insensitive volume. This adds a pass over materialized names, including untracked files. Save a checksummed transition record under `.cogit` keyed by the old and new index checksums. Create files without replacing any arrival, [capture then verify each removal](recovery.md), publish the locked index, then clear the record. An interrupted operation blocks new writers. `cogit recover` checks which index was published. On rollback it can recreate a missing original from a verified object, but **does not delete** newly materialized files: a later edit may be indistinguishable from a file left by the failed operation. Inspect them and move any collisions aside before retrying. Sparse layout changes do not advance the commit or undo cursor. These rules also apply to [split indexes](internals-split.md).

## Bounds and experiment

For P directory arguments the simple prefix loop does O(N × P) comparisons for bounded names; it keeps O(N) entries and validates the full saved tree. It reduces working bytes, not object storage. `cargo test --locked --test sparse` exercises combined split/sparse saves, native flags, collisions, mode restoration and interruption. In the [reference environment](internals.md) with the save harness's `Fixture.seed(200, 'normal')`, `set d00000` materialized 100 files / 1,300 bytes in 46.57 ms and `disable` restored 200 / 2,600 bytes in 745.49 ms (single observations, not a performance claim). Each exposed file requires writing a temporary inode, syncing it and linking without replacement. Avoiding those writes is the point of narrowing the checkout. Run `python3 -B scripts/lab_checkout.py target/release/cogit` from the source root; see `target/internals/checkout.log`. Recreated files initially have zero stat hints: Git's low-level `diff-files --name-only` reported 100 potentially dirty files, although all bytes and modes matched. A verified `update-index --refresh` removed those reports without changing content.
