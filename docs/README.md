# cogit feature guides

[Project overview](../README.md) · [Interrupted an update? Start here](recovery.md)

These guides follow the local Rust checkout. Check the [changelog](../CHANGELOG.md) for the first release of each feature. Version 0.2.1 predates the implementation labs. Use a separate disposable repository for each experiment, not the checkout itself.

- **Learn by doing:** [Start the course](course.md) with a first save and file rescue. Use the [curriculum](curriculum.md) to trace the [feature guides](feature-map.md) and [18 labs](lab-map.md) to Rust and Git.
- **Implement Git in Rust:** [Follow one file](#follow-the-file) into a commit and a two-branch merge. Then try the [implementation labs](internals.md): inspect the bytes, trace the algorithm and test where a shortcut would give a wrong answer.
- **Compare with Git:** [Predict which edit gets saved](tracking.md#predict-the-next-save), run the [self-cleaning walkthroughs](../README.md#compare-with-git) or [find a test by feature](testing.md).
- **Use cogit:** Start with the [quick start](../README.md#quick-start), then try [tracking and selective saves](tracking.md) and [editing the last local save](editing-saves.md).
- **Keep work safe:** [Move and restore files](restore.md), [undo and shelve](operations.md), or [check repository integrity](check.md).
- **Set up the CLI:** [Identity scopes](config.md), [help, compatibility and completions](cli.md).
- **Plan an upgrade:** Check the [draft compatibility contract](compatibility.md) and [evidence by source version](compatibility.md#upgrade-evidence-by-source-version) before writing to a copy.
- **Check the evidence:** [Linux and macOS results](readiness.md#linux-and-macos-results) · [Open questions](roadmap.md#open-questions) · [Changelog](../CHANGELOG.md).

## Set up a practice directory

Start a fresh Bash session at the root of the source checkout on macOS or Linux. Run the following commands and check the printed path before continuing. The exercises create, change, and remove files inside this directory.

```sh
cargo build --locked
export PATH="$PWD/target/debug:$PATH"
practice=$(mktemp -d "${TMPDIR:-/tmp}/cogit.XXXXXXXX") && cd "$practice" && pwd
```

## Follow the file

| Step | Question | Commands |
| --- | --- | --- |
| 1. [Repository](repository.md) and [identity](config.md) | Where do repository settings and my name go? | `init`, `config` |
| 2. [Objects](objects.md) | How do bytes become a blob, then a named tree entry? | `hash-object`, `cat-file`, `mktree`, `ls-tree` |
| 3. [Git index](staging.md) | How does selecting a version differ from tracking a file? | `pick`, `ls-files`, `write-tree` |
| 4. [Status and diff](status-diff.md) | Why can one file have two changes? | `cogit` (no arguments), `status`, `diff` |
| 5. [Commits](commits.md) | Which version was saved? | `save`, `commit-tree` |
| 6. [History and refs](history.md) | How does HEAD find a commit and its parents? | `log`, `show`, `rev-parse`, `update-ref` |
| 7. [Branches](branches.md) | How is creating a branch different from switching to it? | `branch`, `switch` |
| 8. [Merge](merge.md) | When does a merge need a second parent? | `merge` |
| 9. [Restore](restore.md) | How do I get a missing file back? | `restore`, `restore --from` |
| Finish with [integrity checks](check.md) | Can both readers walk the saved history? | `check --full`, `git fsck` |

The merge exercise uses the default whole-path algorithm. In a **different** repository, compare [line merge and conflict stages](staging.md#inspect-a-line-merge) with [replaying a commit](commits.md#replay-a-change-onto-a-different-parent). Which command leaves unresolved entries in the index?

[Recovery](recovery.md) is a separate troubleshooting guide, not a step to run in a healthy repository. After the exercises, leave the practice directory with `cd ..`. Keep the printed directory for inspection or remove just that directory once you no longer need it.

## Three states to keep apart

| State | What it holds | What changes it |
| --- | --- | --- |
| HEAD | A reference or a direct commit ID. The commit points to a tree. | `save`, `amend`, `unsave`, `switch`, `merge`, low-level `update-ref` |
| Index | Tracked names, modes, blob IDs, stages and flags | `track`, `forget`, `save`, `amend`, `unsave`, `rm`, `switch`, `merge`, `sparse-checkout` |
| Worktree | The actual files you edit | Your editor, `rm`, `switch`, `restore`, `merge`, `sparse-checkout` |

[Local operations](operations.md) record changes to these three states separately from Git commits. `undo` and `redo` can move refs, change tracking or write files, depending on the operation.

Ordinarily `track` registers a path and `save` reads its current bytes. The index exercise uses the compatibility commands `pick` and `unpick` to select a version or undo that selection. When the index holds a picked change, `save` records the picked snapshot instead of later edits. `restore` copies a saved or explicitly picked version back to disk.

## Further reading

- [Pro Git: Git Objects](https://git-scm.com/book/en/v2/Git-Internals-Git-Objects), [repository layout](https://git-scm.com/docs/gitrepository-layout), and [index format](https://git-scm.com/docs/gitformat-index)
- [Write yourself a Git!](https://wyag.thb.lt/)
- [Low-level Git in practice](https://www.slideshare.net/youhei/git-12695573) and [Git from the bottom up](https://keijinsonyaban.blogspot.com/2011/05/git.html) (Japanese)
- [Building Git in a hands-on workshop](https://youtu.be/-4rcs6SgT0o) (Japanese) and [shumon84/git-log](https://github.com/shumon84/git-log/)
- [How to build Git](https://www.slideshare.net/DQNEO/git-yapcasia-2015-dqneo), [Git as a key-value store](https://qiita.com/DQNEO/items/0233a680b0f9471db9ee), and [Implementing Git in Rust](https://zenn.dev/garebare/articles/8bd5d66003dd6e) (Japanese)
