# Restore a tracked file

[Feature guides](README.md) · Step 9 · [Previous: Merge](merge.md) · [Interrupted update?](recovery.md)

`cogit restore <path>` copies one file **from the index to the worktree**. It does not move HEAD, unstage a change, or remove untracked files. This is different from [recovering an interrupted operation](recovery.md).

## Recover a missing file

In the practice directory, `note` contains `C` after the merge. Stage a new version, then simulate losing the file. Run this example only in the disposable directory from the [setup](README.md#set-up-a-practice-directory).

```sh
printf 'D\n' > note
cogit add note
rm note
cogit status
cogit restore note
test "$(cat note)" = D
test "$(git --git-dir=.cogit show HEAD:note)" = C
cogit status
git --git-dir=.cogit --work-tree=. fsck --full --strict
```

Before the restore, `MD note` means you staged a modification and then removed the working file. Afterward, `M  note` means the staged edit is still there. You got `D`, not the older committed `C`. The practice repository intentionally ends with a staged change.

## Decide whether to replace an edit

If the file exists and differs from the index, `restore` refuses to overwrite it by default.

1. Review `cogit diff` and `cogit diff --cached`. Save a separate copy of the working file outside the repository.
2. Run `cogit hash note` to identify the current bytes. This is the ID of the version you would **discard**, not the version you want to restore.
3. Only if you intend to replace those bytes, supply that reviewed ID in `cogit restore --expect <current-blob-id> note`. If the ID no longer matches, stop and review the new edit.

A blob ID covers contents, not the executable bit. CoGit also restores the indexed file mode. It stores the approved preimage as a blob for interrupted-operation recovery, so do not use this workflow for sensitive data.

If you already staged the deletion with `rm` or `add`, the path is no longer in the index. `restore` cannot recover it from HEAD. Inspect `cogit ls-tree HEAD` and the corresponding blob with `cogit cat-file -p <id>` before deciding what to put back.

[Restore implementation](../src/workspace.rs) · [Guarded restore tests](../tests/branches.rs)
