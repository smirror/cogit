# Initialize a repository

[Feature guides](README.md) · Step 1 · [Next: Objects](objects.md)

Start in the [empty practice directory](README.md#set-up-a-practice-directory). `cogit init` creates `.cogit` in the current directory. It does not use or replace `.git`.

```sh
cogit init
cogit config user.name 'cogit Demo'
cogit config user.email demo@example.com
cat .cogit/HEAD
git --git-dir=.cogit symbolic-ref HEAD
cogit status
```

The file reads `ref: refs/heads/main`. Git prints `refs/heads/main`. The name exists in HEAD, but there is no branch file or commit yet. Git calls this an **unborn branch**. An empty `status` means there are no changes to report. The two `config` commands set a [local identity](config.md) for later saves; `init` itself does not supply one.

For a separate new repository, `cogit init --ref-format=reftable` stores names and logs in [immutable tables](internals-reftable.md). Use `cogit symbolic-ref HEAD` instead of reading the placeholder. There is no in-place migration. To change object format while keeping the reference backend, [convert a clean repository to a new directory](internals-convert.md). Both backends support [explicit reflog expiry](internals-expiry.md).

## What gets created by default

| Path under `.cogit/` | Purpose |
| --- | --- |
| `HEAD` | Current branch name or a detached commit ID |
| `refs/heads/` | Local branch tips, starting with `main` after the first commit |
| `refs/tags/` | Names for objects, including [annotated tags](branches.md) |
| `objects/` | Loose blobs, trees, commits and tag objects |
| `objects/pack/` | [Packfiles and their indexes](objects.md) |
| `objects/info/` | Optional [commit-graph](history.md) |
| `config` | Repository format and [local commit identity](config.md) |
| `info/exclude` | Local [ignore patterns](staging.md#ignore-rules) |

The [index](staging.md) is written when you [track a file](tracking.md). Running `init` again fills in missing entries without overwriting existing files. It is not a reset or a way to discard history.

In the [local labs](internals.md), look for files that appear **after** initialization. A ref update can write `logs/HEAD`; `pack-refs` moves direct names into `packed-refs`, not into an object pack. A [split index](staging.md) needs its `sharedindex.<checksum>` base. Back up the entire directory, not just the loose objects and branch files.

## Discovery and format checks

Most commands search upward from the current directory for the nearest `.cogit`. An incomplete inner repository is an error: cogit will not silently operate on an outer one. Run `cogit init` only where you want a new repository root.

cogit checks existing configuration before discovery or repair. It supports Git repository format 0 (including an omitted version) with SHA-1. For [SHA-256](internals-hash.md), use `cogit init --object-format=sha256` in a fresh directory. Git format 1 requires `extensions.objectFormat=sha256`, `extensions.refStorage=reftable` or both. Other extensions, external includes and continued configuration lines are rejected rather than guessed. If the configuration of a populated repository is missing, restore a matching backup rather than guessing its format. Use a single local filesystem that supports hard links and rename.

To inspect this repository with Git, use `git --git-dir=.cogit --work-tree=. <command>` from the practice root. Plain `git` may find a different `.git` in a parent directory.

[Repository implementation](../src/repository.rs) · [Discovery tests](../tests/repository.rs) · [Format checks](../tests/repository_format.rs)
