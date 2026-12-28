# CoGit feature guides

[Project overview](../README.md) · [Interrupted an update? Start here](recovery.md)

Follow one file, `note`, from the working directory into a Git-compatible commit. Then make two branches change different files and inspect the resulting merge. The examples use the same shell and directory throughout. For a shorter exercise, use the [quick start](../README.md#quick-start). The [Git comparisons](../README.md#compare-with-git) clean up automatically.

## Set up a practice directory

Start a fresh Bash session at the root of the source checkout on macOS or Linux. Run the following commands and check the printed path before continuing. The exercises create, change, and remove files inside this directory.

```sh
cargo build --locked
export PATH="$PWD/target/debug:$PATH"
practice=$(mktemp -d) && cd "$practice" && pwd
```

## Follow the file

| Step | Question | Commands |
| --- | --- | --- |
| 1. [Repository](repository.md) and [identity](config.md) | Where do repository settings and my name go? | `init`, `config` |
| 2. [Objects](objects.md) | How do bytes become a blob, then a named tree entry? | `hash-object`, `cat-file`, `mktree`, `ls-tree` |
| 3. [Everyday tracking](tracking.md) and [Git index exercise](staging.md) | How does tracking a file differ from selecting a version? | `track`, `forget`, `rm`, `ls-files`, `write-tree` |
| 4. [Status and diff](status-diff.md) | Why can one file have two changes? | `cogit` (no arguments), `status`, `diff` |
| 5. [Commits](commits.md) | Which version was saved? | `save`, `commit-tree` |
| 6. [History and refs](history.md) | How does HEAD find a commit and its parents? | `log`, `rev-parse`, `update-ref` |
| 7. [Branches](branches.md) | How is creating a branch different from switching to it? | `branch`, `switch` |
| 8. [Merge](merge.md) | When does a merge need a second parent? | `merge` |
| 9. [Restore](restore.md) | How do I get a missing file back? | `restore` |

[Recovery](recovery.md) is a separate troubleshooting guide, not a step to run in a healthy repository. After the exercises, leave the practice directory with `cd ..`. Keep the printed directory for inspection or remove just that directory once you no longer need it.

## Three states to keep apart

| State | What it holds | What changes it |
| --- | --- | --- |
| HEAD | A reference or a direct commit ID. The commit points to a tree. | `save`, `switch`, `merge`, low-level `update-ref` |
| Index | Tracked names, file modes and blob IDs | `track`, `forget`, `save`, `rm`, `switch`, `merge` |
| Worktree | The actual files you edit | Your editor, `rm`, `switch`, `restore`, `merge` |

Ordinarily `track` registers a path and `save` reads its current bytes. The index exercise uses the compatibility commands `pick` and `unpick` to show how Git can also select a specific version. `restore` copies a saved or explicitly picked version back to disk.

## Verification

- [Git interoperability, test map, and release results](e3-e4.md)
- [Historical repository and blob checks](e0-e1-verification.md)

## Further reading

- [Pro Git: Git Objects](https://git-scm.com/book/en/v2/Git-Internals-Git-Objects), [repository layout](https://git-scm.com/docs/gitrepository-layout), and [index format](https://git-scm.com/docs/gitformat-index)
- [Write yourself a Git!](https://wyag.thb.lt/)
- [Low-level Git in practice](https://www.slideshare.net/youhei/git-12695573) and [Git from the bottom up](https://keijinsonyaban.blogspot.com/2011/05/git.html) (Japanese)
- [Building Git in a hands-on workshop](https://youtu.be/-4rcs6SgT0o) (Japanese) and [shumon84/git-log](https://github.com/shumon84/git-log/)
- [How to build Git](https://www.slideshare.net/DQNEO/git-yapcasia-2015-dqneo), [Git as a key-value store](https://qiita.com/DQNEO/items/0233a680b0f9471db9ee), and [Implementing Git in Rust](https://zenn.dev/garebare/articles/8bd5d66003dd6e) (Japanese)
