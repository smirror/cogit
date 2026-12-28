# Recover an interrupted worktree update

[Feature guides](README.md) · [Restore a single file](restore.md) · [Verify the result](#verify-the-result)

Use this procedure when cogit reports **`unfinished worktree update`** after a file, index, ref, shelf or [local history](operations.md) update. A rejected merge conflict or a missing file alone does not call for `recover`.

## Before you write anything

1. Stop Git, cogit, editors, and other writers. Back up the entire working directory **including `.cogit`** to a separate location. Keep any files created after the interruption.
2. Do not delete `.cogit/worktree-recovery`. It records the intended and previous ref values, index snapshots, and blob IDs for affected paths. `status` can help you inspect the current state, but it may show a partial update.
3. A killed process can leave `.cogit/index.lock`, `.cogit/HEAD.lock`, or a lock under `.cogit/refs/heads/` or `.cogit/refs/cogit/backup/`. Move a lock to the backup location only if you have confirmed that no writer is active and that this operation left it behind. If ownership is unclear, stop and investigate.

## Run recovery

Run `cogit recover` from the affected repository. It checks the journal, HEAD, index, and affected files before deciding what to do.

| State | Expected action |
| --- | --- |
| Neither changed refs nor the new operation cursor have been published | Restore missing pre-operation files and the previous index. |
| Changed refs have been published | Check the index and expected files, then finish publishing the operation cursor. |
| Refs are unchanged but the new cursor is published | Finish the update, keeping the new index and files. |
| Unexpected ref or index state, corrupt journal, or missing required object | Stop. Keep the backup and journal for manual investigation. |

**Recovery never deletes a worktree file.** Before rollback, cogit lists any existing affected files that differ from their pre-operation state and stops. Even a file that matches the planned output byte for byte might have been created by someone else after the interruption. Review each listed file, move it outside the worktree, and retry `cogit recover`. Keep the moved copies until you have reviewed the result.

Only missing files with a known preimage are recreated. An old journal may describe an overlong destination that did not exist before the operation. Recovery leaves that destination alone and restores the other paths. Empty directories can remain.

An interrupted `amend` or `unsave` can leave a [backup ref](editing-saves.md#find-the-original-save) even if the branch did not move. Recovery checks the branch and index, not the presence of that backup. Neither operation writes working files.

## Verify the result

From the repository root, inspect `cogit status`, `cogit ls-files --stage`, and, if HEAD has a commit, `cogit log --oneline`. Compare them with your backup. Run [cogit check](check.md). For an independent integrity check, run `git --git-dir=.cogit --work-tree=. fsck --full`.

A `dangling blob` can be an unreferenced object from staging or a previous edit. It does not by itself mean corruption. A nonzero exit, `missing blob`, or a checksum mismatch needs investigation. Do not delete objects to silence the warning.

## Why recovery is necessary

cogit serializes its own writers, locks the index and relevant refs, checks paths before writing, and rechecks contents and mode before removing a file. It publishes complete files using hard links that cannot replace an existing destination. It updates HEAD only after the files and index are ready.

These safeguards do not make a group of file changes atomic. They cannot prevent every race with an external editor or native Git, or guarantee recovery from power loss or disk failure.

[Journal and recovery tests](../src/workspace.rs) · [Worktree file operations](../src/work.rs) · [Integrity tests](../tests/interop.rs)
