# Merge branches by path

[Feature guides](README.md) · Step 8 · [Previous: Branches](branches.md) · [Next: Restore](restore.md)

`cogit merge topic` integrates `topic` into the **current** branch. It requires the same [clean state and path checks](branches.md#before-switching) as `switch`. It does not switch branches or move `topic`.

## Fast-forward

In the practice repository, `main` is an ancestor of `topic`. All cogit needs to do is bring `main`, the index, and tracked files up to the existing `topic` commit.

```sh
cogit merge topic
test "$(cogit rev main)" = "$topic_tip"
cat extra
cogit merge topic
```

The first merge prints `Fast-forward` and the commit ID. The file `extra` now contains `on topic`. The second merge prints `Already up to date`. Neither creates a commit. After the first merge both names already point to the same commit, so the second has nothing to integrate.

## Two-parent merge

Now let `main` change `note` and `topic` change `extra`. Both branches start from the commit you just fast-forwarded to.

```sh
printf 'C\n' > note
left=$(cogit save 'edit note on main')
cogit switch topic
printf 'updated on topic\n' > extra
right=$(cogit save 'edit extra on topic')
cogit switch main
cogit merge topic
cogit cat-file -p HEAD
test "$(git --git-dir=.cogit log -1 --format=%P)" = "$left $right"
test "$(cat note)" = C
test "$(cat extra)" = 'updated on topic'
```

The new commit has two `parent` lines: the old `main` tip first, then the `topic` tip. Git can read both. The merge combines files by comparing each path's mode and blob ID, or its absence, against the single best common ancestor.

| Change relative to the base | Result |
| --- | --- |
| Neither side changed the path | Keep the base version. |
| Only the current branch changed it | Keep the local addition, edit, or deletion. |
| Only the other branch changed it | Apply the incoming addition, edit, or deletion. |
| Both sides changed it | Refuse the merge, even if the results match. |

## When cogit refuses a merge

In the default mode a same-path edit, add/add, delete/modify, or file/directory conflict stops the merge before it changes HEAD, the index, or tracked files. Unrelated histories and multiple best common ancestors are also rejected.

With `merge --lines` (0.5.0+), [multiple best bases](internals-merge.md#two-best-bases) are recursively combined if they merge cleanly. A conflict **inside the base** is refused before a session starts. Inspect `cogit merge-base --all main topic` and the candidate trees, not `resolve`, in that case. No mode merges unrelated histories.

A content conflict between the final tips in `--lines` mode **does** write [unmerged index stages](staging.md#inspect-a-line-merge). Inspect `ls-files --stage`, then `resolve` each path and `merge --continue`, or `merge --abort`. Since 0.4.0 this mode [follows unambiguous file renames](internals-merge.md#when-an-edit-follows-a-move). A rename/delete conflict is recorded at the destination. For two different destinations, resolve the old name and both new names; choose `--take delete` for names you do not want. No conflict markers are installed. If the target is occupied, back up and move the obstruction aside before retrying.

Inspect `cogit log --oneline main`, `cogit log --oneline topic`, and `cogit ls-tree` for each tip. Read the relevant blob IDs with `cogit cat-file -p <id>` and reconcile changes in a separate working copy. Do not run `recover` for an ordinary conflict; it is for an [interrupted worktree update](recovery.md).

[Merge implementation](../src/cmd/merge.rs) · [Conflict and parent-order tests](../tests/merge.rs)
