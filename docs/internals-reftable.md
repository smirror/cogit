# Publish refs and their logs together

In the [files backend](internals-refs.md), a branch, HEAD and each log may be separate files. Locking one file does not publish all four at once. Git's [reftable format](https://git-scm.com/docs/reftable) instead writes immutable sorted tables and replaces one manifest, `reftable/tables.list`. The manifest is the commit point for a reference transaction, **not** for the worktree or undo journal.

## Watch a stack grow and shrink

Use an empty disposable directory, a configured identity and Git with reftable and `git refs verify` (tested with Git 2.54). The deletion below permanently removes one test log record.

```sh
cogit init --ref-format=reftable
g() { git --git-dir=.cogit --work-tree=. "$@"; }
test "$(g rev-parse --show-ref-format)" = reftable
test "$(cogit symbolic-ref HEAD)" = refs/heads/main
printf first >a
cogit track a
one=$(cogit save first)
printf second >a
two=$(cogit save second)
g update-ref refs/heads/native "$one"
test "$(cogit rev-parse native)" = "$one"
cogit update-ref -d refs/heads/native "$one"
test "$(cogit show-ref)" = "$(g show-ref)"
test "$(g rev-parse 'HEAD@{1}')" = "$one"
cogit reflog delete 'HEAD@{1}'
test "$(g reflog --format=%H HEAD)" = "$two"
test "$(cogit rev-parse 'main@{1}')" = "$one"
list=.cogit/reftable/tables.list
wc -l "$list"
test "$(wc -l <"$list")" -gt 1
cogit pack-refs --all
test "$(wc -l <"$list")" -eq 1
g refs verify
test "$(g show-ref)" = "$two refs/heads/main"
test "$(g reflog --format=%H HEAD)" = "$two"
g fsck --strict
```

The branch and HEAD share a tip but not a log. A deletion record (a *tombstone*) masks a key in an older table. Compaction must neither resurrect that key nor lose the branch history. Low-level `update-ref -d NAME OLD`, `update-ref --no-deref NAME NEW OLD` and `symbolic-ref NAME TARGET` change names without checking out files. These forms and `reflog delete NAME@{N}` require reftable; use branch and switch commands for ordinary work. Do not use low-level edits as a substitute for undo.

## Follow an update

1. [Discovery](../src/repository.rs) checks repository version 1, `extensions.refStorage`, the [object format](internals-hash.md), the manifest and Git's placeholder `HEAD` and `refs/heads` files. The real HEAD lives in a table. New repositories default to files. Reinitialization is not conversion; different repositories may use different backends, but never overlay both in one store.
2. [Decode](../src/refs/reftable/codec.rs) prefix-compressed names, restart points, direct IDs, peel hints and symbolic targets. Log keys combine a name with a reversed update number, sorting recent movements first. Log blocks use zlib. The footer repeats the header and has a CRC; this does **not** checksum every ref value.
3. [Merge the records](../src/refs/reftable.rs) from oldest to newest. Under `tables.list.lock`, compare the expected ref chain, not just the final ID. Write the changed refs and logs at one new update number. [Publication](../src/refs/reftable/stack.rs) validates the prospective stack, syncs the new table and directory, rechecks the sources and replaces the manifest by rename. `pack-refs` also locks retiring tables and syncs the new manifest's directory before removing old tables.
4. An interrupted write can leave an unlisted file, not a new live tip. Never add it to the list by hand. Stop writers, back up the **whole** repository, inspect locks and follow [recovery](recovery.md) for a pending worktree operation. Never remove a live lock. Restore a verified complete backup for missing or damaged listed tables. Older cogit versions cannot open this layout.

Git can use block indexes to seek to a key. For clarity cogit scans the entire stack, including native indexed tables. With T tables, B stored bytes, D decoded bytes and N records, a snapshot costs O(T) table opens, O(B) read I/O, O(D + N log N) work for bounded keys and O(B + D) memory. An append writes a delta plus a new list but rechecks existing bytes. Compaction rewrites the live snapshot, trading write cost for fewer files. Limits: 64 KiB manifest, 64 MiB stored stack, 128 MiB decode budget and a single output block per section with 24-bit block lengths. Compact before hitting limits. Time-based expiry shares the [files policy](internals-expiry.md), but publishes through the stack.

## Collect objects without compacting refs

Just walking `refs/` misses native pseudo-refs and objects named only by a log. [The marker](../src/gc/roots.rs) walks the merged records once, including both nonzero endpoints of every remaining log entry, plus indexes, operation records and backups. Masked keys are not live. [The inventory](../src/gc/inventory.rs) rejects unlisted tables, locks and files-backend overlays. After preparing a private pack with the same object hash, [publication](../src/gc/publish.rs) holds `tables.list.lock` across the final inventory check and object-directory exchange. GC does not change the stack. Table scanning adds O(B + D) memory for the snapshot and O(N) root visits, not one stack scan per name. See [GC](internals-gc.md) for the object traversal and interruption rules.

Continue only in the disposable repository above. Keep all other writers stopped.

```sh
g() { git --git-dir=.cogit --work-tree=. "$@"; }
cp .cogit/reftable/tables.list stack-before
cogit gc
cogit gc --apply
cmp stack-before .cogit/reftable/tables.list
g refs verify
g fsck --strict
```

## Expire a log without moving its tip

[Expiry](../src/refs/reflog/expire.rs) evaluates the strict cutoff against movement timestamps, not table creation times. Unlike deleting the oldest table, adding [tombstones](../src/refs/reftable.rs) for the selected `(name, update number)` keys cannot hide unrelated refs or logs. After taking the manifest lock, cogit compares the original log and rechecks the inventory before publication. For K deletions, a scan of the snapshot adds O(K log K) ordered insertions and one delta table, not K separate rewrites. Preview writes nothing. A later `pack-refs` can drop the masked records.

Continue in the same disposable fixture. The cutoff below deliberately expires every remaining HEAD entry, not the branch log. This cannot be undone. Git stores an empty-log marker. `git reflog show HEAD` can fall back to the branch when no HEAD movements remain, so check existence separately from the actual HEAD log.

```sh
g() { git --git-dir=.cogit --work-tree=. "$@"; }
tip=$(g rev-parse HEAD)
branch=$(g reflog --format=%H main)
cogit reflog expire HEAD --expire=9999999999 --dry-run
cmp stack-before .cogit/reftable/tables.list
cogit reflog expire HEAD --expire=9999999999 --apply
cogit pack-refs --all
g reflog exists HEAD
test -z "$(cogit reflog HEAD)"
test "$tip" = "$(g rev-parse HEAD)"
test "$branch" = "$(g reflog --format=%H main)"
g refs verify
```

Run `cargo test --locked --test reftable_maintenance` for [both hashes, log-only roots, shelves and lock failures](../tests/reftable_maintenance.rs).

Run `cargo test --locked --test reftable` for [both writer directions](../tests/reftable.rs), 1,100 native branches, stale writers, interrupted operations, invalid stacks, symbolic chains and tombstones. The [stack unit test](../src/refs/reftable/stack.rs) also displaces a lock before publication.
