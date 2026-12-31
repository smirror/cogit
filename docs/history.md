# Follow history and inspect references

[Feature guides](README.md) · Step 6 · [Previous: Commits](commits.md) · [Next: Branches](branches.md)

A branch is a name for a commit. In the practice repository, `HEAD` points to `refs/heads/main`, which now contains the second commit ID.

```sh
cogit log --oneline
cogit show
test "$(cogit rev-parse HEAD)" = "$second"
test "$(cogit rev main)" = "$second"
cogit cat-file -p HEAD
test "$(git --git-dir=.cogit rev-parse HEAD^)" = "$first"
```

The log shows `record B` followed by `record A`. The `parent` line in the second commit points to the first. To inspect that first commit with cogit in this shell, use `cogit show "$first"`. The last command uses **Git**, not cogit, because `HEAD^` is a Git revision expression.

## Inspect one save

`cogit show` prints the current commit's metadata, message and diff. In the exercise, look for `-A` and `+B`. Compare with `cogit diff`, which shows **pending** changes instead. `show` reads saved objects, so editing a file after saving it does not change the output.

Use `cogit show <revision>` to inspect another commit. A root commit is compared with an empty tree. A merge lists every parent but shows changes relative to the first parent, the branch that received the merge. To change the last local save, see [amend and unsave](editing-saves.md).

## Resolve a name

Use a full hexadecimal ID (40 digits for SHA-1, 64 for [SHA-256](internals-hash.md)), `HEAD`, an unambiguous local branch or [tag](branches.md), or a full name beginning with `refs/`. The object must match the command: for example `show` needs a commit. Abbreviated IDs, `HEAD~1` and `HEAD^` are not supported.

In the local checkout, `rev-parse` (`rev`) and `cat-file` inspect an annotated tag object itself. Compare `cogit rev release` with `cogit rev 'release^{}'` to follow the tag chain to its target. `^{commit}` also requires that target to be a commit. `log` (`history`), `show`, `ls-tree`, `diff` and `restore --from` follow tags automatically.

## Walk the parents

`cogit log --graph [start]` draws one line per commit. `*` marks a save and `|` marks a continuing line of history. A merge opens lanes for its parents. Shared ancestors appear once, after their children. Use `cogit cat -p <id>` to check the exact parent IDs.

`log [start]` defaults to `HEAD`. It walks parents breadth-first in recorded order and prints each shared ancestor once. This is not necessarily date order or Git's default ordering. `--oneline` prints the full ID and the first message line. Missing or corrupt parents are errors, not the end of history.

In the [history lab](internals-graph.md), try `cogit log --topo-order` on branches of unequal length. Unlike breadth-first traversal, it waits for every child before printing a parent. `cogit log --path src` (or `cogit log -- src`) walks all parents but reports changes to one repository-relative file or directory **against each commit's first parent**. It does not follow renames or combine with `--graph`.

`cogit commit-graph write --changed-paths` builds a separate index from HEAD and refs, including generation numbers and optional changed-path Bloom filters. `cogit commit-graph verify` checks it against stored objects. Compare path history before and after building it: a negative filter can skip a tree comparison, but a positive still needs checking. Missing or unusable graph data falls back to ordinary traversal. New commits need not be in the index to appear in the log.

Use `cogit commit-graph write --split --changed-paths` to create or append to a [chain of layers](internals-graph.md#append-a-layer). This can convert a single graph. Check with `cogit commit-graph verify --split`. Once split, use `--split=replace` on write to consolidate the reachable history, not plain `write`. Older layers stay on disk for concurrent readers. Back up the repository first and do not mix writers.

## Trace a saved line

Use `cogit blame [REV] -- PATH` with a repository-relative path. The default revision is HEAD, even when the file has unsaved changes. The columns are original commit ID, original name, original and final line numbers, and content. An exact rename can leave every line attributed to an earlier name. `--line-porcelain` prints Git-style headers, filenames and content, not full Git metadata. See [the blame lab](internals-blame.md) for merges, ambiguous alignments and resource limits.

## Follow a name instead of a parent

`cogit reflog` shows HEAD movements newest first. Use `cogit reflog main` for a branch or `cogit reflog refs/tags/release` for a tag. A switch can move HEAD between branches at the **same** ID. Use `cogit rev-parse 'HEAD@{0}'` for the current value, `cogit show 'main@{1}'` for the previous branch value. These are movements, not parents. Only numeric HEAD and branch selectors are supported. The [undo cursor](operations.md) also tracks file and index changes; a reflog does not.

For [explicit expiry](internals-expiry.md), preview `cogit reflog expire main --expire 1100000000` in a practice repository. Use absolute Unix seconds; `--expire-unreachable` can supply a separate cutoff. `--apply` recomputes the plan and irreversibly removes matching log records. It is not part of undo or automatic GC. Back up everything and stop other writers first.

`cogit pack-refs` (also `--all`) writes direct refs into `.cogit/packed-refs` and removes matching loose copies. Symbolic refs stay loose. A later loose value wins; only absence allows fallback. Compare `cogit rev main` before and after packing. This changes how names are stored, not the [objects](objects.md) they name. See the [refs lab](internals-refs.md).

## Update a ref conditionally

`cogit update-ref <HEAD-or-full-ref> <new-id> <expected-old-id>` moves the ref only if the old value still matches. Use forty zeroes (64 in a SHA-256 repository) as the expected value **only** to require a new ref. With symbolic HEAD this updates the branch; with detached HEAD it updates HEAD itself. It does not synchronize the index or worktree. For a normal branch change, use [switch](branches.md) instead.

cogit rejects paths outside the ref namespace, cycles, and symlinks. It locks and rechecks the reference chain and its old value before renaming the prepared lock file into place. On a mismatch, inspect `rev-parse` and `log` rather than assuming the earlier value is still safe. The comparison uses the effective ID even if the old value is packed. A successful `update-ref` is not an undo step.

[Low-level example](../README.md#build-a-commit-by-hand) · [Ref implementation](../src/refs.rs) · [Concurrency tests](../tests/refs.rs) · [History tests](../tests/history.rs)
