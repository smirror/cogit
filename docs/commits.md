# Commit a staged snapshot

[Feature guides](README.md) · Step 5 · [Previous: Status and diff](status-diff.md) · [Next: History and refs](history.md)

`cogit commit -m <message>` and `cogit save -m <message>` use the same code. Both build a tree from the index, record the current commit as the parent if one exists, and update the current ref. Neither stages or rewrites the worktree.

```sh
first=$(cogit save -m 'record A')
cogit st
cogit ls-tree HEAD
cogit ls-files --stage
cogit hash note
test "$(git --git-dir=.cogit show HEAD:note)" = A
test "$(cat note)" = B
cogit add note
second=$(cogit commit -m 'record B')
cogit status
```

After `save`, `st` shows ` M note`. Compare the blob ID in `ls-tree HEAD` with the one in `ls-files --stage`: both still describe `A`. The ID from `hash note` describes `B`. After the second commit, all three versions agree and `status` prints nothing.

## Identity and errors

Set `user.name` and `user.email` once with [cogit config](config.md), as in the [repository exercise](repository.md). The environment variables `GIT_AUTHOR_NAME`, `GIT_AUTHOR_EMAIL`, `GIT_COMMITTER_NAME`, and `GIT_COMMITTER_EMAIL` override individual fields. A missing identity, blank message, or unchanged index prevents a normal commit. If the branch changed while the commit was being written, inspect [history](history.md) before retrying.

Optional `GIT_AUTHOR_DATE` and `GIT_COMMITTER_DATE` accept RFC 3339 or `@seconds ±HHMM`, for example `@1700000000 +0530`. The default is the current time in UTC. Precision is one second; leap seconds are rejected.

## Create a commit without moving a branch

`cogit commit-tree <tree-id> [-p <parent-id>]... [-m <message>]...` writes a commit and prints its ID. Parent order matters. Repeated `-m` options supply paragraphs; without `-m`, CoGit reads standard input, preserving the final newline if present. Multiple parents alone do not combine files. Use [merge](merge.md) to integrate changes.

The first blank line separates headers from the message. For new commits, names, emails, and messages must be UTF-8 without Unicode noncharacters. CoGit trims boundary punctuation and whitespace from identities and rejects newlines, angle brackets, or empty results. Reading a stored commit does not normalize it: `cat-file -p` preserves even a non-UTF-8 message. Unsupported headers and NUL bytes in messages are rejected.

[Commit encoding](../src/object/commit.rs) · [Commit creation](../src/cmd/commit_tree.rs) · [Object ID comparisons](../tests/commit.rs)
