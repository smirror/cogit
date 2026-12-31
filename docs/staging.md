# Stage changes in the index

[Feature guides](README.md) · Step 3 · [Previous: Objects](objects.md) · [Next: Status and diff](status-diff.md)

For everyday use, [track a file once](tracking.md) and save the current contents. This exercise instead uses the legacy `pick` command to explore Git’s index explicitly.

The previous exercise stored a blob and a tree, but neither operation added `note` to the index. Stage it now and compare the resulting tree with the one you built by hand.

```sh
cogit ls-files
cogit pick note
cogit ls-files --stage
test "$(cogit write-tree)" = "$tree"
printf 'B\n' > note
cogit ls-files --stage
```

The first listing is empty. Both later listings show `100644`, the blob ID for `A` followed by a newline, stage `0`, and `note`. Editing the file does **not** update that entry. `write-tree` stores the indexed snapshot and prints its ID without creating a commit or moving HEAD.

## Choose the scope

| Command | Effect |
| --- | --- |
| `cogit pick note src` | Stage additions, edits, and deletions under the specified paths. `add` is an alias for `pick`. |
| `cogit unpick note` | Reset the index entry to the last saved version without changing the working file. A new file becomes untracked again. |
| `cogit pick .` / `cogit unpick .` | Limit the operation to the current directory and its descendants. |
| `cogit pick -A` / `cogit unpick -A` | Apply across the whole repository, even from a subdirectory. Explicit paths narrow the scope. |
| `cogit rm note` | Remove an unchanged tracked file and stage its deletion. Refuse staged or unstaged edits. |
| `cogit ls-files -s -z` | List mode, ID, stage, and raw name with NUL record terminators. |
| `cogit ls-files -u` | Show only unresolved paths and their stages. |
| `cogit ls-files -t` | Label cached (`H`), skipped (`S`) and unmerged (`M`) paths. |
| `cogit ls-files --debug` | Show stored timestamps, device, inode, owner, size and flags without refreshing them. |

Before the first save, `unpick` simply removes the chosen entries from the index. For a picked deletion, `unpick` restores the index entry, **not** the file. If you edited a file after picking it, unpicking keeps the newest file on disk but drops the intermediate version from the index. Review `cogit diff --staged` first.

Paths are literal and relative to the current directory. Absolute paths, `..`, metadata components (`.git`, `.cogit`), and traversal through symlinks are rejected. Empty directories are not tracked. Avoid file/directory swaps and names that differ only by case or Unicode normalization.

## Ignore rules

cogit reads the root `.gitignore` and `.cogit/info/exclude`. It skips blank lines and comments. It supports simple names, directory names ending in `/`, literal paths relative to the root, and leading-star suffix patterns such as `*.tmp`. These rules apply only to untracked files.

Nested ignore files, negation, escaping, general glob patterns, and global Git excludes are not supported. **Do not rely on ignore rules to protect secrets.** Inspect `status` before staging and `diff --cached` before committing. Staging already writes file contents to the object store.

## On disk

The v2–v4 index has a `DIRC` signature, version and entry count, sorted entries, extensions, and a [repository-format checksum](internals-hash.md) (SHA-1 or SHA-256). Fixed-width integers are big-endian. Versions 2 and 3 store a NUL-terminated path and pad the entry to a multiple of eight bytes. [Version 4](internals-index.md#how-does-index-v4-compress-paths) reuses the previous name's prefix and drops padding. Inspect the version with `cogit update-index --show-index-version` (0 means absent), or convert with `cogit update-index --index-version=4`. For padded output, `--index-version=2` and `--index-version=3` both choose version 3 only when extended flags require it. Updates take `index.lock`, check the old state, sync the new file and rename it into place.

Stage 0 holds the selected version. An unresolved path can instead have stages 1 (base), 2 (ours) and 3 (theirs); a missing side has no entry. Inspect these with `cogit ls-files --stage`. `write-tree` refuses unresolved entries rather than choosing a side. Newly tracked files use the v3/v4 intent-to-add flag and the empty blob ID; `write-tree` omits them. Unknown mandatory extensions are errors. Unrecognized optional extensions can be lost on rewrite.

## Inspect a line merge

In a separate clean practice repository, `cogit merge-base --all main topic` lists the best common ancestors. Plain `merge` requires exactly one; `merge --lines` can [consolidate multiple clean bases](internals-merge.md#two-best-bases). The [walkthrough](merge.md) uses the conservative default, which compares whole paths. The local `cogit merge --lines topic` instead compares both sides' edits in the base file's line coordinates. It can combine identical changes or text edits separated by unchanged lines. Distinct touching or overlapping edits can conflict. It can [follow unambiguous file renames](internals-merge.md#when-an-edit-follows-a-move), but it does not line-merge binary data.

If the merge stops with unresolved stages, HEAD and working files stay at ours. There are no conflict markers. Use `cogit ls-files --stage` and `cogit cat -p <blob-id>` to inspect the alternatives. Keep tracked files clean.

- `cogit resolve note --take ours` selects stage 2; `--take theirs` selects stage 3. A missing side or `--take delete` selects deletion.
- `cogit resolve note --file resolution` uses the contents and executable bit of a separate file in the worktree. Review that file before selecting it.
- After resolving every path, `cogit merge --continue` creates and checks out the two-parent result. To discard the pending resolutions instead, `cogit merge --abort` restores the original index without rewriting working files. [Replaying commits](commits.md#replay-a-change-onto-a-different-parent) handles conflicts differently.

## What can change without changing the tree?

Try these [local implementation labs](internals.md) separately from the walkthrough, starting with a clean save. Compare `ls-files --stage` and the tree ID, not the raw index bytes.

- **File metadata:** `cogit update-index --refresh` checks contents and modes before recording stat data. It does not stage edits. `cogit update-index --stats` counts cache hits, file reads and bytes without updating the index. Even matching timestamps can be too recent to trust. [Stat and cache-tree lab](internals-index.md)
- **Subtree IDs:** Run `cogit write-tree --stats` twice. The tree ID goes to stdout, the verified blob and reused/rebuilt directory counts to stderr. The optional `TREE` cache can avoid rebuilding directories, not verifying blobs. The command can update this cache in a flat index without pending registrations.
- **Index layout:** `cogit update-index --split-index` writes a shared base and an overlay with a `link` extension. `--no-split-index` returns to a self-contained index. Neither changes the selected versions or prunes old bases. Keep the overlay and its base together. [Split index lab](internals-split.md)
- **Sparse index (0.3.0+):** `cogit sparse-checkout set --sparse-index src` applies the checkout below and collapses fully skipped directories. Inspect their tree IDs with `cogit ls-files --sparse -s`; omit `--sparse` for individual files. `cogit sparse-checkout set --no-sparse-index src` keeps the same selection with a flat index. Run `cogit update-index --no-split-index` before requesting this layout if you use a split index. [Format and recovery](internals-sparse.md#sparse-index)
- **Files on disk:** `cogit sparse-checkout set src` keeps tracked files under the saved `src` directory and **removes other clean tracked files from disk**. Their entries remain, marked skip-worktree. `cogit sparse-checkout disable` restores skipped files without replacing new arrivals. Use literal directories, not patterns; there are no persistent rules for future files. Disable before switching, merging or changing skipped paths. [Sparse checkout lab](internals-sparse.md)

[Index codec](../src/index.rs) · [Tree construction](../src/snapshot.rs) · [Staging tests](../tests/stage.rs) · [Index tests](../tests/index.rs)
