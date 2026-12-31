# Check a repository without changing it

Run these commands from the root of a practice repository with no other writers:

```sh
cogit check
cogit check --full
git --git-dir=.cogit --work-tree=. fsck --full --strict
```

`check` starts at HEAD, the current values of repository refs (including [reftable](internals-reftable.md) refs), and every index stage. It follows annotated tag targets, commit parents, trees and blobs, checking link types, object framing, IDs and encoding. An unborn local branch before the first save is valid.

`--full` also checks objects outside those roots and verifies every [packed copy](objects.md), even if an object is available loose. In a separate practice repository, write unique text to a new, untracked `note`, store it with `cogit hash -w note` and repeat both checks. Only `--full` reports `unreferenced blob <id>`. Git may say `dangling blob` instead. cogit lists all unreachable IDs, not just the tips of unreachable graphs.

An `OK` summary and exit status zero mean the selected checks passed. A missing
object, broken link, invalid ref, bad checksum or corrupt object stops the walk
with a diagnostic on standard error and a nonzero status. Preserve the entire
directory, compare with a backup and investigate before writing again. The
command never repairs the repository or compares your edits with HEAD. Use
`cogit status` for edits and [recovery](recovery.md) for interrupted updates.
See [format limits](../README.md#compatibility) and [tests](../tests/check.rs).

## Unreferenced is not the same as disposable

`check` does not use reflogs, [undo records or the shelf](operations.md) as roots or verify those records. An old pick can still be needed for replay. **Do not delete objects by hand or run Git pruning on `.cogit`.** Use `cogit commit-graph verify` to check the optional [history index](history.md) separately.

In the local [implementation labs](internals.md), compare `check --full` with `cogit gc`, a **preview**. The [collector](../src/gc.rs) also protects every commit and tag object, both sides of reflog movements, shadowed packed refs, shared indexes, operation records and the objects they reference. Unknown metadata, locks or interrupted updates can block collection. Investigate rather than removing files to make it run.

`cogit gc --apply` recomputes the plan, repacks protected objects and **permanently discards unprotected blobs and trees**. There is no undo or grace period. Use only in an idle, disposable lab repository with a separate complete backup. Stop all other programs accessing it, including Git. Allow space for a second store; publication requires filesystem support for atomic directory exchange. If interrupted, preserve both copies and any `.cogit/gc-*` directory. `recover` is not a GC rollback command.
