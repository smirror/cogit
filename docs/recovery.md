# Recover an interrupted worktree update

[Feature guides](README.md) · [Restore a single file](restore.md) · [Verify the result](#verify-the-result)

Use this procedure when cogit reports **`unfinished worktree update`** after a file, index, ref, shelf or [local history](operations.md) update. A conflict or a missing file alone does not call for `recover`.

In the local labs, `.cogit/merge-state` and `.cogit/replay-state` describe paused operations. Keep them. For an ordinary conflict, follow the [line merge](staging.md#inspect-a-line-merge) or [replay](commits.md#replay-a-change-onto-a-different-parent) instructions with the command that stopped. If cogit also reports an unfinished worktree update, back up and recover that update first.

## Did the save finish?

A failed command and a missing commit are different problems. In the [closed-pipe trials](readiness.md#linux-and-macos-results), `save` moved the branch successfully but could not print the result. Running it again could save a later edit you meant to keep separate.

If the only error was writing output, **inspect before retrying**. Use `cogit log --oneline` to locate the tip, `cogit show` to check its parent and changes, and `cogit status` to identify edits still on disk or in the index. Compare the tip with the ID from before the command if you have it. A repeated message alone does not identify a commit. If the expected save is present, do not repeat it. If the outcome is unclear or an update is unfinished, preserve the state first. Output failure alone is not a reason to run `recover`.

## Before you write anything

1. Stop Git, cogit, editors, and other writers. Back up the entire working directory **including `.cogit`** to a separate location. Keep any files created after the interruption.
2. Preserve `.cogit/worktree-recovery` (ref values, index snapshots and affected blob IDs) or `.cogit/sparse-transition` (index checksums and paths to hide). Keep any [shared index base](internals-split.md) with its index. `status` can help you inspect the current state, but it may show a partial update.
3. Look under `.cogit/` for `index.lock`, `HEAD.lock`, locks under `refs/heads/`, `refs/tags/`, `refs/remotes/` or `refs/cogit/backup/`, or `reftable/tables.list.lock`. Other operations can leave `config.lock`, `reftable/*.ref.lock`, reflog locks under `logs/`, commit-graph locks under `objects/info/` or `objects/pack/multi-pack-index.lock`. Preserve these separately; a reflog lock may contain the original log. Move a worktree update lock to the backup location only if you have confirmed that no writer is active and that this operation left it behind. If ownership is unclear, stop and investigate.

During a worktree update, a removal first moves the working name to `.cogit/worktree-capture` by exclusive rename, then verifies the captured bytes and mode. This avoids unlinking an editor's replacement after hashing the old inode. If interrupted with this slot occupied, **move the capture to a separate safe location and inspect it** before retrying recovery. Never discard it on the assumption that it is a duplicate. The journal can restore recorded originals, but not later edits that were never captured. Keep other writers closed, including processes editing files through open descriptors. A filesystem without exclusive rename cannot perform these removals.

## Run recovery

Run `cogit recover` from the affected repository. For a [sparse transition](internals-sparse.md), the old index checksum means restore missing originals but keep newly materialized files. The new checksum means finish the transition. A different checksum or overlapping journals stop recovery. Preserve the backup and inspect any collisions before retrying.

For a worktree journal, recovery checks HEAD, the index and affected files. It compares effective ref values, whether loose or packed. A [reflog](history.md#follow-a-name-instead-of-a-parent) entry is not proof of completion; a crash after moving a ref can leave the log incomplete.

| State | Expected action |
| --- | --- |
| Neither changed refs nor the new operation cursor have been published | Restore missing pre-operation files and the previous index. |
| Changed refs have been published | Check the index and expected files, then finish publishing the operation cursor. |
| Refs are unchanged but the new cursor is published | Finish the update, keeping the new index and files. |
| Unexpected ref or index state, corrupt journal, or missing required object | Stop. Keep the backup and journal for manual investigation. |

**Recovery never deletes a worktree file.** Before rollback, cogit lists any existing affected files that differ from their pre-operation state and stops. Even a file that matches the planned output byte for byte might have been created by someone else after the interruption. Review each listed file, move it outside the worktree, and retry `cogit recover`. Keep the moved copies until you have reviewed the result.

Only missing files with a known preimage are recreated. An old journal may describe an overlong destination that did not exist before the operation. Recovery leaves that destination alone and restores the other paths. Empty directories can remain.

An interrupted `amend` or `unsave` can leave a [backup ref](editing-saves.md#find-the-original-save) even if the branch did not move. Recovery checks the branch and index, not the presence of that backup. Neither operation writes working files.

If an explicit [reflog expiry](internals-expiry.md) stops with a log lock, keep both the log and its lock. Stop all writers, preserve a complete backup, and compare both copies with your pre-expiry backup and preview. The lock can contain the original log after exchange. Do not discard either copy or retry blindly.

`recover` does not repair a missing pack or index partner, rebuild reflogs or reverse [garbage collection](check.md). Preserve any incomplete pack pair or `.cogit/gc-*` directory along with the live store. Do not prune or rerun maintenance to clear an error.

## Verify the result

From the repository root, inspect `cogit status`, `cogit ls-files --stage`, and, if HEAD has a commit, `cogit log --oneline`. Compare them with your backup. Run [cogit check](check.md). For an independent integrity check, run `git --git-dir=.cogit --work-tree=. fsck --full`.

A `dangling blob` can be an unreferenced object from staging or a previous edit. It does not by itself mean corruption. A nonzero exit, `missing blob`, or a checksum mismatch needs investigation. Do not delete objects to silence the warning.

## Why recovery is necessary

cogit serializes its own writers, locks the index and relevant refs, checks paths before writing, and rechecks contents and mode before removing a file. It publishes complete files using hard links that cannot replace an existing destination. It updates HEAD only after the files and index are ready.

These safeguards do not make a group of file changes atomic. They cannot prevent every race with an external editor or native Git, or guarantee recovery from power loss or disk failure.

[Journal and recovery tests](../src/workspace.rs) · [Worktree file operations](../src/work.rs) · [Integrity tests](../tests/interop.rs)
