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

Before the first save, `unpick` simply removes the chosen entries from the index. For a picked deletion, `unpick` restores the index entry, **not** the file. If you edited a file after picking it, unpicking keeps the newest file on disk but drops the intermediate version from the index. Review `cogit diff --staged` first.

Paths are literal and relative to the current directory. Absolute paths, `..`, metadata components (`.git`, `.cogit`), and traversal through symlinks are rejected. Empty directories are not tracked. Avoid file/directory swaps and names that differ only by case or Unicode normalization.

## Ignore rules

CoGit reads the root `.gitignore` and `.cogit/info/exclude`. It skips blank lines and comments. It supports simple names, directory names ending in `/`, literal paths relative to the root, and leading-star suffix patterns such as `*.tmp`. These rules apply only to untracked files.

Nested ignore files, negation, escaping, general glob patterns, and global Git excludes are not supported. **Do not rely on ignore rules to protect secrets.** Inspect `status` before staging and `diff --cached` before committing. Staging already writes file contents to the object store.

## On disk

The v2 index has a `DIRC` signature, version and entry count, sorted entries, extensions, and a SHA-1 checksum. Integers are big-endian. Each entry includes a NUL-terminated path and padding to an eight-byte boundary. CoGit writes zeroes for cached stat fields and reads file contents when comparing. Compare `ls-files --stage` rather than expecting identical index bytes after Git refreshes its cache.

Only stage 0 is supported. Newly tracked paths use the v3 intent-to-add flag and an empty blob ID until saved. `write-tree` skips these paths. CoGit rejects other special flags, required extensions, duplicates, unsorted entries, and paths that would be both a file and a parent directory. It skips optional extensions with uppercase signatures and drops them on rewrite. Updates use an exclusive `index.lock`, validate the old state, sync the new file, and rename it into place.

[Index codec](../src/index.rs) · [Tree construction](../src/snapshot.rs) · [Staging tests](../tests/stage.rs) · [Index tests](../tests/index.rs)
