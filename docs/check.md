# Check a repository without changing it

Run these commands from the root of a practice repository with no other writers:

```sh
cogit check
cogit check --full
git --git-dir=.cogit --work-tree=. fsck --full --strict
```

`check` reads HEAD, loose refs and the Git index. It follows commit parents,
trees and blobs, checking each link's expected type and each object's framing,
content ID and encoding. An unborn local branch before the first save is valid.

`--full` also reads loose objects outside those roots. For example, hash a file
with `cogit hash -w note` without tracking it. If nothing refers to its contents,
you'll see `unreferenced blob <id>`. Git may say `dangling blob` instead. cogit
lists all unreachable objects, not just the tips of unreachable graphs. An old
pick, [undo record or shelf](operations.md) may still need them. **Do not delete
or prune them.** The local operation cursor and shelf are not Git reachability
roots; `check` is not a validator for their metadata.

An `OK` summary and exit status zero mean the selected checks passed. A missing
object, broken link, invalid ref, bad checksum or corrupt object stops the walk
with a diagnostic on standard error and a nonzero status. Preserve the entire
directory, compare with a backup and investigate before writing again. The
command never repairs the repository or compares your edits with HEAD. Use
`cogit status` for edits and [recovery](recovery.md) for interrupted updates.
See [format limits](../README.md#compatibility) and [tests](../tests/check.rs).
