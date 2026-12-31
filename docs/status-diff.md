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
| ` A note` | A newly tracked file is on disk but has no picked contents. |
| ` ! note` | A newly registered file disappeared before its first save. |
| `?? note` | The file is untracked. |

No output on success means there are no reported changes. Ignored untracked files are not listed. For an unmerged index, use [ls-files --stage](staging.md#inspect-a-line-merge) instead of the two-column view. If a tracked file is missing by mistake, use [restore](restore.md) **before** staging the deletion.

`cogit diff <revision>` compares a saved tree with the current tracked working files, even if there are picks. After the [first save](commits.md), try `cogit diff main --name-status` for a path summary. Until then, `main` has no tree to compare. For an annotated tag, `diff` follows the tag to [the commit target](history.md#resolve-a-name). Do not combine a revision with `--cached`.

cogit prints unified diffs for UTF-8 text. Content with a NUL or invalid UTF-8 gets a binary change notice instead. A mode change can appear without changed lines. The output is for review, not a full Git patch format.

## Compare algorithms in the local checkout

`cogit diff --algorithm myers` (the default) finds a shortest sequence of line insertions and deletions. Try `--algorithm patience` on repeated text: it prefers lines unique to both sides as anchors and falls back to Myers where there are none. Different hunks can describe the same change. See the [diff lab](internals-diff.md).

By default a move appears as a deletion and an addition. `cogit diff -M --name-status` pairs removed and added paths, not untracked files. `R100` means an unambiguous identical blob. For edited text, each side must be the other's unique best match, sharing at least 50% of the larger file's bytes in whole lines. Ties stay separate; above 10,000 remaining pairs only exact detection runs. This inference changes the display, not the stored tree or `status`.

[Comparison code](../src/cmd/daily.rs) · [Git comparison tests](../tests/daily.rs)
