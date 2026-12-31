# Commit a staged snapshot

[Feature guides](README.md) · Step 5 · [Previous: Status and diff](status-diff.md) · [Next: History and refs](history.md)

`cogit save "message"` normally records the current versions of [tracked files](tracking.md), builds a tree, records the current commit as the parent if one exists, and updates the index and current ref. It does not rewrite worktree files. The previous exercise deliberately used `pick` to prepare a specific version, so the first save honors that version. The second save needs no `pick`.

```sh
first=$(cogit save 'record A')
cogit st
cogit ls-tree HEAD
cogit ls-files --stage
cogit hash note
test "$(git --git-dir=.cogit show HEAD:note)" = A
test "$(cat note)" = B
cogit diff main --name-status
git --git-dir=.cogit --work-tree=. diff main --name-status
second=$(cogit save 'record B')
cogit status
```

The shell captures the two commit IDs in `$first` and `$second` for [History](history.md). After the first `save`, `st` shows ` M note`. Compare the blob ID in `ls-tree HEAD` with the one in `ls-files --stage`: both still describe `A`. The ID from `hash note` describes `B`. Now `main` exists: both path summaries report `M` for `note` because the file still differs from the saved tree. After the second commit, all three versions agree and `status` prints nothing.

To inspect the result, use [show](history.md#inspect-one-save). To correct or undo an unpublished save, see [amend and unsave](editing-saves.md).

## Identity and errors

The [repository exercise](repository.md) set a local identity. Check [identity precedence](config.md#which-identity-is-recorded) if the recorded author or committer differs from it. A missing identity, blank message, or unchanged snapshot prevents a normal commit. If the branch changed while the commit was being written, inspect [history](history.md) before retrying.

Optional `GIT_AUTHOR_DATE` and `GIT_COMMITTER_DATE` accept RFC 3339 or `@seconds ±HHMM`, for example `@1700000000 +0530`. The default is the current time in UTC. Precision is one second; leap seconds are rejected.

## Create a commit without moving a branch

`cogit commit-tree <tree-id> [-p <parent-id>]... [-m <message>]...` writes a commit and prints its ID. Parent order matters. Repeated `-m` options supply paragraphs; without `-m`, cogit reads standard input, preserving the final newline if present. Multiple parents alone do not combine files. Use [merge](merge.md) to integrate changes.

The first blank line separates headers from the message. For new commits, names, emails, and messages must be UTF-8 without Unicode noncharacters. cogit trims boundary punctuation and whitespace from identities and rejects newlines, angle brackets, or empty results. Reading a stored commit does not normalize it: `cat-file -p` preserves even a non-UTF-8 message. Unsupported headers and NUL bytes in messages are rejected.

## Replay a change onto a different parent

In a separate [local lab](internals.md), start with a clean, fully populated checkout on an **unpublished local branch**. Back up the practice repository first. Unlike `commit-tree`, these commands can replace working files, the index and the branch tip.

- `cogit cherry-pick <revision>` applies one non-merge commit's change to the current tip. This is not `pick`, which stages a file.
- `cogit rebase <revision>` replays the current branch's linear series, oldest first, onto the named commit. It needs a common ancestor and does not replay merges.
- For [interactive editing](internals-interactive.md), write `cogit rebase --plan <revision>` to a new untracked file. Keep the header and all IDs. Reorder lines, use `fixup` to combine with the previous commit or `edit` to stop and split. Start with `cogit rebase <revision> --todo <file> --unpublished` only if nobody else relies on the old history. At an edit stop use `cogit rebase --continue --split <path> -m <message>` for a proper subset, then `cogit rebase --continue` for the remainder.

Compare the original and replayed objects with `cogit cat -p <id>`. The [replay code](../src/cmd/replay.rs) uses the original parent as the base, the new parent as ours and the original commit as theirs. It preserves the author and message but records the new parent and committer. Changing a parent changes the ID even when the tree is identical.

A conflict leaves the original checkout in place and saves a plan in `.cogit/replay-state`. Use the **same command** with `--abort` to discard the pending plan. To continue after reviewing the conflict, `--continue --file <path>` takes contents and mode from a separate file in the worktree for exactly one conflict. `--continue --take ours`, `theirs` or `delete` chooses for **all conflicts in that patch**; a missing side means deletion. The next patch can stop again. Only the finished series is checked out, with a [backup ref](editing-saves.md#find-the-original-save) and one [undo step](operations.md).

[Commit encoding](../src/object/commit.rs) · [Commit creation](../src/cmd/commit_tree.rs) · [Object ID comparisons](../tests/commit.rs)
