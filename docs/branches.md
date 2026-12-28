# Create and switch branches

[Feature guides](README.md) · Step 7 · [Previous: History and refs](history.md) · [Next: Merge](merge.md)

`branch topic` creates a name at the current commit. It does **not** select the branch. `switch topic` selects it and updates tracked files and the index to match.

```sh
cogit branch topic
cogit branch
cogit switch topic
printf 'on topic\n' > extra
cogit add extra
topic_tip=$(cogit commit -m 'add extra')
cogit switch main
test ! -e extra
cogit branch
```

Both listings mark `main` with `*`. The file `extra` disappears when you return to `main` because only `topic` tracks it. The commit is still available through `cogit log topic`.

## Before switching

- Make a first commit before creating a branch. Use a short local name such as `topic` or `feature/docs`, not `refs/heads/topic`, `HEAD`, or a full object ID.
- Check `cogit status`. Both staged changes and edits to tracked files block a switch, even if the other branch would leave those files alone. Commit the changes on the current branch or back them up first.
- Untracked files can stay unless a target path would overwrite them. This includes ignored files. Move a conflicting file outside the worktree before retrying.
- A symlink, unsafe name, or file blocking a required directory can also stop the operation. CoGit checks every component, including names below directories that do not exist yet. See [path limits](../README.md#compatibility).

A failed preflight leaves HEAD, the index, and worktree files unchanged. A later I/O failure is different: a multi-file update is not atomic. If CoGit reports an unfinished update, follow [recovery](recovery.md) rather than starting another switch.

[Branch implementation](../src/branch.rs) · [Worktree checks](../src/work.rs) · [Branch tests](../tests/branches.rs)
