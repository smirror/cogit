# Local undo and redo

## Where am I, and what would undo do?

Run `cogit context` once to see the current ref and commit, its parents, the
last three **applied** local operations, the proposed undo, and working changes.
The three examples below are independent. For this one, start on `main` with a clean, saved `note` and no `review` branch or shelf:

```sh
printf 'draft\n' >> note
cogit save 'Draft' note
cogit switch review
printf 'second draft\n' >> note
cogit shelve
cogit context
cogit undo --preview
cogit undo
```

The newest operation is `shelve`, not `save`. Its undo restores the edit on
`review` without moving HEAD. If you edit `note` after shelving, `context`
reports why undo is blocked. Move conflicting work aside before retrying. Use
`cogit log --graph` for more commit history. The cursor is not a complete audit
trail: undone steps move to the redo side.

The design takes the idea of a focused neighborhood from [Sapling Smartlog](https://sapling-scm.com/docs/overview/smartlog/)
and distinguishes operations from commits as in `jj op log`. Unlike a command
that snapshots on inspection, this view does not record edits or reconcile
history. One workspace guard covers both the history and working changes;
competing cogit writers must retry. The view also rechecks HEAD and the logical
index for external changes. It does not freeze edits by other programs.
It combines information previously spread across `status`, `log` and
`undo --preview`, plus recent operations not shown by those three commands.

## Preview and replay

Start just after a local save on `main`. Undo should move the tip back and leave the working bytes alone. Compare the original commit ID with the tip after redo.

```sh
cogit undo --preview
cogit undo
cogit redo --preview
cogit redo
```

The preview lists the proposed ref, index and working-file changes. It checks
expected refs, visible lock files, index and file preimages without creating
locks or writing data. It cannot predict late changes or disk failures. The real
command checks for conflicts again. If the
expected branch, index or a file to be replaced has changed, inspect `cogit
status`, back up your work and move conflicting files aside. Do not remove a lock
while another writer might be active.

- `track`, `forget`, `pick` (`add`) and `unpick` undo the **index** change, not
  subsequent edits. `save` (`commit`), `amend` and `unsave` restore the previous
  tip and index. Undoing a first save returns to an unborn branch. Redo restores
  the exact original ID, not a newly timestamped save.
- Branch creation, rename, deletion, [commit tags](branches.md), `switch` (including new
  branches) and `merge` record the relevant refs. A checkout also records the
  files it replaced. A completed [cherry-pick or rebase](commits.md#replay-a-change-onto-a-different-parent)
  records one operation, not one per patch. `mv`, `rm` and `restore` record
  working file changes.
- Read commands, no-ops, failed attempts, `init`, `config`, loose object writes,
  `update-ref`, `recover`, empty directories, backup refs and edits made by other
  programs are not undo steps. A successful new recorded operation after undo
  clears redo. Never rewrite a branch that others rely on.

## Set work aside

Start on `main` with a saved `note`, an unsaved edit to it and an empty shelf. Unlike the first example, you will shelve **before** switching to `review`.

```sh
cogit shelve
cogit switch review
# Inspect or save work on review, then return.
cogit switch main
cogit unshelve
```

There is **one shelf per repository**. `shelve` restores the last save (or an
empty tree before the first save). It preserves tracked additions, edits,
executable bits, deletions, pending registrations and picks. It doesn't capture
untracked files. If you used `forget` but left the file in place, move it aside
first: restoring the saved path over that file would be unsafe.

Return to the original branch, tip and index before `unshelve`. If a path is
occupied or modified, the shelf stays available. This includes changes to the
index alone: if a new registration was missing on disk when shelved, that path
must still be absent before unshelving. cogit will not silently start tracking
a file created there later. Back up the new work and move
conflicting files aside or restore their expected state, then retry. A successful
restore consumes the shelf. Both commands are undoable: undoing `unshelve` puts
the work back on the shelf; undoing `shelve` returns it to your worktree.

## Storage and interruptions

The repository-wide stacks survive process exit. `.cogit/operations` is a
checksummed cursor over immutable `operation-<id>` files. A record stores both
sets of refs and four Git index snapshots (old/new index and file pre/postimages).
File contents live in blobs, loose or packed. No extra commits are made.
These records are separate from [reflogs](history.md#follow-a-name-instead-of-a-parent):
undoing a ref movement can append another movement to a reflog. Replay restores
logical values, not the previous loose or packed layout. Index refresh, split
and sparse layout changes, `pack`, `pack-refs` and `gc` are not undo steps.

**Do not run Git pruning on `.cogit`.** Git cannot see these local roots. Even
`cogit check --full` can report a blob needed here as unreferenced; compare the
[collector's preview](check.md#unreferenced-is-not-the-same-as-disposable).
There is no automatic expiry; back up the whole repository and treat old file
contents as sensitive.

The worktree [recovery journal](recovery.md) contains both cursor states. A crash
before publication may require moving files aside, even when their contents look
right. If only some refs of a rename were published, keep both names, the journal
and a backup; inspect the refs before retrying recovery. Publication across
multiple files is not atomic.
