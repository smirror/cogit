# Local undo and redo

```sh
cogit undo --preview
cogit undo
cogit redo --preview
cogit redo
```

The preview lists the proposed ref, index and working-file changes. It doesn't
write or reserve anything. The real command checks for conflicts again. If the
expected branch, index or a file to be replaced has changed, inspect `cogit
status`, back up your work and move conflicting files aside. Do not remove a lock
while another writer might be active.

- `track`, `forget`, `pick` (`add`) and `unpick` undo the **index** change, not
  subsequent edits. `save` (`commit`), `amend` and `unsave` restore the previous
  tip and index. Undoing a first save returns to an unborn branch. Redo restores
  the exact original ID, not a newly timestamped save.
- Branch creation, rename, deletion, lightweight tags, `switch` (including new
  branches) and `merge` record the relevant refs. A checkout also records the
  files it replaced. `mv`, `rm` and `restore` record working file changes.
- Read commands, no-ops, failed attempts, `init`, `config`, loose object writes,
  `update-ref`, `recover`, empty directories, backup refs and edits made by other
  programs are not undo steps. A successful new recorded operation after undo
  clears redo. Never rewrite a branch that others rely on.

## Set work aside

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
The content lives in loose blobs. No extra commits are made. These records are
local, not Git refs or reflogs: **do not prune or pack objects**. A blob reported
as unreferenced by Git may still be needed here. There is no automatic expiry;
back up the whole repository, and treat old file contents as sensitive.

The worktree [recovery journal](recovery.md) contains both cursor states. A crash
before publication may require moving files aside, even when their contents look
right. If only some refs of a rename were published, keep both names, the journal
and a backup; inspect the refs before retrying recovery. Publication across
multiple files is not atomic.
