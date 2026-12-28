# Initialize a repository

[Feature guides](README.md) · Step 1 · [Next: Objects](objects.md)

Start in the [empty practice directory](README.md#set-up-a-practice-directory). `cogit init` creates `.cogit` in the current directory. It does not use or replace `.git`.

```sh
cogit init
cogit config user.name 'CoGit Demo'
cogit config user.email demo@example.com
cat .cogit/HEAD
git --git-dir=.cogit symbolic-ref HEAD
cogit status
```

The file reads `ref: refs/heads/main`. Git prints `refs/heads/main`. The name exists in HEAD, but there is no branch file or commit yet. Git calls this an **unborn branch**. An empty `status` means there are no changes to report.

## What gets created

| Path under `.cogit/` | Purpose |
| --- | --- |
| `HEAD` | Current branch name or a detached commit ID |
| `refs/heads/` | Local branch tips, starting with `main` after the first commit |
| `objects/` | Loose blobs, trees, and commits |
| `config` | Repository format and [local commit identity](config.md) |
| `info/exclude` | Local [ignore patterns](staging.md#ignore-rules) |

The [index](staging.md) is written when you [track a file](tracking.md). Running `init` again fills in missing entries without overwriting existing files. It is not a reset or a way to discard history.

## Discovery and format checks

Most commands search upward from the current directory for the nearest `.cogit`. An incomplete inner repository is an error: CoGit will not silently operate on an outer one. Run `cogit init` only where you want a new repository root.

CoGit checks existing configuration before discovery or repair. It supports Git repository format 0 (including an omitted version) with SHA-1. SHA-256, extensions, external includes, and continued configuration lines are rejected rather than guessed. Use a single local filesystem that supports hard links and rename.

To inspect this repository with Git, use `git --git-dir=.cogit --work-tree=. <command>` from the practice root. Plain `git` may find a different `.git` in a parent directory.

[Repository implementation](../src/repository.rs) · [Discovery tests](../tests/repository.rs) · [Format checks](../tests/repository_format.rs)
