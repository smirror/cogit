# Read status and compare changes

[Feature guides](README.md) · Step 4 · [Previous: Staging](staging.md) · [Next: Commits](commits.md)

Normally `cogit` lists tracked changes and untracked files, and `cogit diff` compares tracked files with the last save. This exercise uses [existing picks](tracking.md#existing-picks) instead: the index contains `A`, the file on disk contains `B`, and there is no commit yet.

```sh
cogit
cogit status
cogit diff --cached
cogit diff
cogit diff --name-status
```

With no arguments, `cogit` shows the branch and suggests what to do next. `note` appears twice: `A` is **Picked for save**, while the later edit to `B` is **Not picked**. Picking it again would replace `A` with `B` in the index.

For compact output, `status` (alias `st`) prints `AM note`. These letters describe **two different comparisons**:

```text
HEAD (empty)  -- A: added -->  index (A)  -- M: modified -->  worktree (B)
              diff --cached                diff
```

`diff --cached` shows `+A`, the addition that a commit would record. `diff` shows `-A` and `+B`, the edit that would stay on disk. `--staged` is an alias for `--cached`. Add `--name-status` to either comparison for change codes and paths without file contents.

## Decode the two columns

A space means no change on that side. `A` means added, `M` modified, and `D` deleted. `??` marks an untracked path, which is not part of either diff.

| Output | Interpretation |
| --- | --- |
| `AM note` | A new file is staged and then edited. |
| ` M note` | Only the worktree has changed. |
| `M  note` | An edit is staged; the worktree matches it. |
| ` D note` | A tracked file is missing on disk but still in the index. |
| `D  note` | The deletion is staged. |
| `?? note` | The file has not been staged. |

No output means there are no reported changes. Ignored untracked files are not listed. If a tracked file is missing by mistake, use [restore](restore.md) **before** staging the deletion.

`cogit diff <revision>` compares a saved tree with the current tracked working files, even if there are picks. Try `cogit diff main --name-status` for a path summary, or pass a lightweight tag, full ref or commit ID. Do not combine a revision with `--cached`.

cogit prints unified diffs for UTF-8 text. Content with a NUL or invalid UTF-8 gets a binary change notice instead. A mode change can appear without changed lines. Renames appear as deletion and addition. The output is for review, not a full Git patch format.

[Comparison code](../src/cmd/daily.rs) · [Git comparison tests](../tests/daily.rs)
