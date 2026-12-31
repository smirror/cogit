# Restore a tracked file

[Feature guides](README.md) · Step 9 · [Previous: Merge](merge.md) · [Interrupted update?](recovery.md)

`cogit restore <path>` copies one file **from the index to the worktree**. It does not move HEAD, unstage a change, or remove untracked files. A new [registration](tracking.md) alone has no contents to restore. If you lose the file before its first pick or save, recover the bytes from a separate copy.

If `.cogit/index` itself is missing and HEAD has saved files, stop. Restore the
complete index from a verified backup before any working-copy update. Include
the matching `sharedindex.<checksum>` base for a [split index](internals-split.md).
A single-file restore cannot reconstruct the other registrations or picks.
If a file is absent because of [sparse checkout](internals-sparse.md), use
`cogit sparse-checkout disable` to bring skipped files back.

## Recover a missing file

In the practice directory, `note` contains `C` after the merge. Stage a new version, then simulate losing the file. Run this example only in the disposable directory from the [setup](README.md#set-up-a-practice-directory).

```sh
printf 'D\n' > note
cogit pick note
rm note
cogit status
cogit restore note
test "$(cat note)" = D
test "$(git --git-dir=.cogit show HEAD:note)" = C
cogit status
git --git-dir=.cogit --work-tree=. fsck --full --strict
```

Before the restore, `MD note` means you staged a modification and then removed the working file. Afterward, `M  note` means the staged edit is still there. You got `D`, not the older committed `C`. The practice repository intentionally ends with a staged change.

## Move a file or read an older save

`cogit mv note archive/note` moves one tracked regular file to an unused path,
creating missing parent directories. The contents and executable bit move with
it, including unsaved edits. Finish existing picks first. A subsequent `save`
records a deletion and addition, not a special rename object.

`cogit restore --from main note` reads the path and executable bit from a
commit, not the index. Use a branch, tag, full ref or full commit ID.
Annotated tags are [peeled to the commit](history.md#resolve-a-name).
An existing tracked path keeps its index entry; an absent, untracked path is
registered again. An **existing untracked file is never replaced**. A path
missing from the selected save is an error, not a deletion. Review the result
with `cogit diff` before saving. Both commands support [undo](operations.md).

## Decide whether to replace an edit

If the file exists and differs from the index, `restore` refuses to overwrite it by default.

1. Review `cogit diff` and `cogit diff --cached`. Save a separate copy of the working file outside the repository.
2. Run `cogit hash note` to identify the current bytes. This is the ID of the version you would **discard**, not the version you want to restore.
3. Only if you intend to replace those bytes, supply that reviewed ID in `cogit restore --expect <current-blob-id> note`. If the ID no longer matches, stop and review the new edit.

A blob ID covers contents, not the executable bit. cogit also restores the indexed file mode. It stores the approved preimage as a blob for interrupted-operation recovery, so do not use this workflow for sensitive data.

If you picked a deletion with `rm` or `pick`, the path is no longer in the index. For a previously saved file, `cogit unpick note` restores its index entry from HEAD. The file is still missing on disk until you run `cogit restore note`.

[Restore implementation](../src/workspace.rs) · [Guarded restore tests](../tests/branches.rs)
