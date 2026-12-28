# Create and switch branches

[Feature guides](README.md) · Step 7 · [Previous: History and refs](history.md) · [Next: Merge](merge.md)

`switch topic` creates `topic` at your current commit if the name is new. If it already exists, cogit switches to its tip without moving it. Switching to your current branch does nothing. To create a branch **without** switching, use `branch topic` instead.

```sh
cogit switch topic
cogit branch
printf 'on topic\n' > extra
cogit track extra
topic_tip=$(cogit save 'add extra')
cogit switch main
test ! -e extra
cogit branch
```

The first listing marks `topic` with `*`, the second marks `main`. The file `extra` disappears when you return to `main` because only `topic` tracks it. The commit is still available through `cogit log topic`.

## Before switching

- Make a first commit before creating a branch. Use a short local name such as `topic` or `feature/docs`, not `refs/heads/topic`, `HEAD`, or a full object ID.
- Run `cogit` to check for tracked changes. Pending changes block a change of branch, even when creating a new branch. Save the changes on the current branch or back them up first.
- Check the spelling of the name: a valid but mistyped name creates a new branch. cogit reports whether it created the branch or switched to an existing one.
- Untracked files can stay unless a target path would overwrite them. This includes ignored files. Move a conflicting file outside the worktree before retrying.
- A symlink, unsafe name, or file blocking a required directory can also stop the operation. cogit checks every component, including names below directories that do not exist yet. See [path limits](../README.md#compatibility).

## Rename, delete or label a save

`cogit branch -m topic review` renames a branch and updates symbolic HEAD if
needed. `cogit branch -d review` requires that you switch away first and that
the tip be reachable from HEAD, including through a second parent. There is no
force delete. Rename and delete use exact names and respect ref locks.

`cogit tag baseline` names HEAD; `cogit tag baseline main` instead names the
current tip of main. Tags are lightweight refs to commits, not branches: saving
does not move them. `cogit tag` lists names and `cogit tag -d baseline` removes
the name, not the object. Deletion is limited to lightweight tags pointing to
commits: cogit cannot undo the removal of a Git tag pointing to a blob, tree
or annotated tag object. Choose unused short names. If Git created an ambiguous
branch/tag pair, use `refs/heads/...` or `refs/tags/...` to read it.

A failed preflight leaves HEAD, the index, and worktree files unchanged. A later I/O failure is different: a multi-file update is not atomic. If cogit reports an unfinished update, follow [recovery](recovery.md) rather than starting another switch.

[Branch implementation](../src/branch.rs) · [Worktree checks](../src/work.rs) · [Branch tests](../tests/branches.rs)
