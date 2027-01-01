# cogit

cogit is a small version control system for learning how Git works by implementing it in Rust. It uses Git objects and refs, but tries a different everyday workflow: register a file once, then save its current contents. You can also stage an exact version and use Git itself to check which bytes were saved.

cogit stores its metadata in **`.cogit`**, not `.git`. It still writes real files when you switch branches, restore a file, or merge. Use a disposable directory, not a working copy you depend on.

- **New to version control?** [Save your first file](#quick-start), then [rescue a missing file](docs/course.md#first-save-and-rescue) in a fresh practice directory.
- **Already use Git?** [Predict what gets committed](docs/tracking.md#predict-the-next-save) after a second edit, then [check the result with Git](#commit-what-you-staged).
- **Reading the Rust?** [Build a commit by hand](#build-a-commit-by-hand), then follow the [18 implementation labs](docs/course.md) from the index to a local transfer.

[Feature guides](docs/README.md) · [Compatibility](#compatibility) · [Recovery](docs/recovery.md) · [Roadmap and maintenance](docs/roadmap.md) · [Changelog](CHANGELOG.md)

## Project status

**Upgrading from 0.2.0?** Back up the entire worktree and `.cogit`, then install **0.2.1 or later** before restoring with a missing index, deleting tags created by Git, or restoring a shelf that includes a missing newly tracked file. See the [safety fixes](CHANGELOG.md#safety-fixes).

**Source version: 0.17.0.** See [GitHub Releases](https://github.com/smirror/cogit/releases) for published versions. This checkout is for local learning and experiments, not a stability guarantee. Check the [changelog](CHANGELOG.md) before upgrading. The guides and [implementation labs](docs/internals.md) describe this checkout. Use a fresh practice repository: older binaries cannot read all the new storage layouts.

The [macOS and Linux trials](docs/readiness.md#linux-and-macos-results) checked which data survived failed saves and interrupted updates. They did not test migration to a different implementation or establish that people find cogit easier to use than Git.

If you find a problem, [open an issue](https://github.com/smirror/cogit/issues/new) with your operating system, `cogit --version`, and a minimal example using disposable files. Include `git --version` if the two tools disagree. Do not attach a private worktree or `.cogit` directory.

## Quick start

Install [rustup](https://rustup.rs/) on macOS or Linux. From the source root, use Cargo to build a release binary in `./bin/`. No Makefile is needed.

```bash
cargo install --path . --root . --locked
./bin/cogit --version
export PATH="$PWD/bin:$PATH"
```

The `export` makes `cogit` available in this shell after you change directories. To install it for your user instead, run `cargo install --path . --locked` and put Cargo's bin directory (usually `~/.cargo/bin`) on your `PATH`.

Try a first commit in an empty practice directory. Check the printed path before running `init`; stop if setup fails. Set your identity once per repository:

```bash
practice=$(mktemp -d "${TMPDIR:-/tmp}/cogit.XXXXXXXX") && cd "$practice" && pwd
cogit init
cogit config user.name "cogit Demo"
cogit config user.email demo@example.com
echo "Hello" > hello.txt
cogit track hello.txt
cogit
cogit save "First commit"
cogit log --oneline
```

Before the save, `cogit` shows which file will be included:

```text
Branch: main

Tracked changes:
  New       hello.txt

Next save: current tracked contents and removals across the repository.
```

`save` prints the commit ID. `log --oneline` repeats it with the message. Your ID will differ:

```text
040c40b5bc22f5a57020097044b94cb4bd1e1956
040c40b5bc22f5a57020097044b94cb4bd1e1956 First commit
```

`cogit config --list` shows the identity saved in `.cogit/config`. It does not change your Git settings. See [configuration](docs/config.md) for overrides and removal. Stay in this directory for [local history](#try-the-local-history). When finished, use `pwd` to identify the practice directory and `cd -` to return to the source root. Remove only the practice directory once you no longer need it.

### Everyday commands

| To… | Run |
| --- | --- |
| See your branch, changes and next steps | `cogit` |
| Start tracking a new file | `cogit track <path>` |
| Stop tracking a file but keep it on disk | `cogit forget <path>` |
| Review tracked changes since the last save | `cogit diff` |
| Save tracked changes, or just the picked versions if present | `cogit save "message"` |
| Save one tracked file or directory when nothing is picked | `cogit save "message" <path>` |
| Inspect the last save or an earlier one | `cogit show` or `cogit show <revision>` |
| Fold all tracked changes into the last local save | `cogit amend` or `cogit amend "new message"` |
| Undo the last local save but keep working files | `cogit unsave` |
| Switch to a branch, creating it if needed | `cogit switch <name>` |
| Move a tracked file, keeping edits | `cogit mv <old> <new>` |
| Bring back a saved version | `cogit restore --from <revision> <path>` |
| See HEAD, working changes, recent operations and undo readiness | `cogit context` |
| Preview, undo or redo a local operation | `cogit undo --preview`, `cogit undo`, `cogit redo` |
| Set tracked work aside and bring it back | `cogit shelve`, `cogit unshelve` |
| Name a save and compare it to current files | `cogit tag start`, `cogit diff start` |
| See the parent graph | `cogit log --graph` |
| Inspect repository integrity without repairing it | `cogit check`, `cogit check --full` |

**Track once, then just save.** `track` registers a name, not a version. As an **alternative** to the local history example, edit `hello.txt` again, then run `cogit save "Update greeting"`. The current contents are saved. New files stay out until you track them. `track .` registers all currently present, non-ignored files under this directory, not files you create later. See [tracking and selective saves](docs/tracking.md).

Use [`amend` and `unsave`](docs/editing-saves.md) only on unpublished saves. Both keep a backup of the original commit. Run `cogit diff` before amending: even when you supply a message, `amend` includes all tracked changes.

**Check the overview before saving.** If it says **Picked for save**, the next save records the selected versions, leaving later edits on disk. Picking a file identical to the last save does not by itself select a change. See [existing picks](docs/tracking.md#existing-picks).

### Try the local history

Continue in the quick-start directory immediately after the first save:

```bash
cogit tag start
echo 'A second line' >> hello.txt
cogit shelve
cogit unshelve
cogit mv hello.txt greeting.txt
cogit undo --preview
cogit undo
cogit redo
cogit save 'Move greeting'
cogit restore --from start hello.txt
cogit diff start --name-status
cogit log --graph
cogit check --full
```

`greeting.txt` keeps both lines. `hello.txt` is back with one line and is
registered for the next save. Undo and redo did not add commits. The shelf and
operation log are local to `.cogit`; **do not prune objects with Git**, even ones
it calls dangling. [Learn how undo and shelving work](docs/operations.md).

### Exchange one branch locally

After the local exercises, try the [transfer lab](docs/internals-transfer.md) in a new disposable directory. Use only a **trusted local bare Git repository**: its configuration and hooks can run programs. `cogit ls-remote PATH` lists branches. `cogit clone PATH NEW` creates a checkout. Inside it, `cogit fetch PATH NAME` updates the local tracking ref, not the files. `cogit push PATH NAME` publishes the current local tip to that **destination** branch. Supply the peer path each time; there is no saved URL or implicit merge.

## Compare with Git

The following two optional walkthroughs require Git. Run each from the source root in Bash. Each builds the debug CLI, works in a separate temporary directory, and removes that directory on exit.

### Commit what you staged

This exercise uses the older `pick` command to demonstrate how Git’s **index** stores a particular version. Here you pick `A`, then edit the file to contain `B`. `save` records the existing pick, leaving the later edit on disk. With `track` instead of `pick`, it would record `B`.

```sh
cargo build --locked
(
  set -eu
  cogit="$PWD/target/debug/cogit"
  sandbox=$(mktemp -d)
  trap 'rm -rf -- "$sandbox"' EXIT
  cd "$sandbox"
  "$cogit" init
  "$cogit" config user.name 'cogit Demo'
  "$cogit" config user.email demo@example.com
  printf 'A\n' > note
  "$cogit" pick note
  printf 'B\n' > note
  "$cogit"                       # note is both picked and modified
  "$cogit" status                # AM note: staged addition, then modified
  "$cogit" diff --cached         # +A
  "$cogit" diff                  # -A and +B
  "$cogit" save 'record A'
  "$cogit" st                    #  M note: B is still unstaged
  test "$(git --git-dir=.cogit show HEAD:note)" = A
  test "$(cat note)" = B

  "$cogit" pick note
  "$cogit" unpick note
  test "$("$cogit" status)" = ' M note'
  "$cogit" pick note
  "$cogit" save 'record B'
  "$cogit" switch topic          # Creates topic at the current commit
  printf 'example\n' > extra
  "$cogit" track extra
  "$cogit" save 'add extra'
  "$cogit" switch main
  "$cogit" merge topic           # Fast-forward
  "$cogit" log --oneline         # add extra, record B, record A
  rm note                        # Simulate losing a tracked file in this sandbox
  "$cogit" restore note
  test "$(cat note)" = B
  remaining=$("$cogit" status)
  test -z "$remaining"
  git --git-dir=.cogit --work-tree=. fsck --full --strict

  # This time the picked version (B) already matches HEAD.
  before=$("$cogit" rev-parse HEAD)
  "$cogit" pick note
  printf 'C\n' > note
  if "$cogit" commit -m 'nothing staged'; then exit 1; else test "$?" -eq 1; fi
  test "$("$cogit" rev-parse HEAD)" = "$before"
  test "$(git --git-dir=.cogit show :note)" = B
  test "$(cat note)" = C
  "$cogit" save 'record C'
  test "$(git --git-dir=.cogit show HEAD:note)" = C
)
```

Read `status` from left to right: the first column compares the last commit with the index, and the second compares the index with the files on disk. After the first commit, the `A` in `AM note` disappears because the addition is now part of the history. The `M` remains until you stage `B`.

The final `commit -m` **should fail**: `B` is already in the last commit, so there is no staged change. The edit to `C` is still on disk. With no picked change, `save` reads that edit. The important question is [how the index differs from HEAD](docs/tracking.md#predict-the-next-save), not whether you ran `pick`.

### Build a commit by hand

This example separates writing file contents (**blob**), naming them in a directory (**tree**), recording a snapshot (**commit**), and moving a branch (**ref**). Fixed names, dates, and time zones let you check that cogit and Git produce the same commit ID.

```sh
cargo build --locked
(
  set -eu
  cogit="$PWD/target/debug/cogit"
  sandbox=$(mktemp -d)
  trap 'rm -rf -- "$sandbox"' EXIT
  cd "$sandbox"
  "$cogit" --help
  "$cogit" init
  native() { git --git-dir="$sandbox/.cogit" --work-tree="$sandbox" "$@"; }
  native symbolic-ref HEAD  # refs/heads/main
  printf 'hello\n' > hello.txt
  oid=$("$cogit" hash-object -w hello.txt)
  "$cogit" cat-file -t "$oid"  # blob
  "$cogit" cat-file -s "$oid"  # 6
  "$cogit" cat-file -p "$oid"  # hello

  tree=$(printf '100644 blob %s\thello.txt\n' "$oid" | "$cogit" mktree)
  "$cogit" ls-tree "$tree"  # 100644 blob <oid>  hello.txt
  "$cogit" config user.name 'cogit Demo'
  "$cogit" config user.email demo@example.com
  export GIT_AUTHOR_DATE='@1700000000 +0530' GIT_COMMITTER_DATE='@1700000060 -0330'
  first=$("$cogit" commit-tree "$tree" -m 'first')
  test "$first" = "$(native commit-tree "$tree" -m 'first')"
  "$cogit" update-ref HEAD "$first" 0000000000000000000000000000000000000000
  second=$("$cogit" commit-tree "$tree" -p "$first" -m 'same files, new commit')
  "$cogit" update-ref HEAD "$second" "$first"
  test "$("$cogit" rev-parse main)" = "$(native rev-parse HEAD)"
  "$cogit" log --oneline  # The second commit, then its parent
  native log --format='%H %s' HEAD
)
```

The two commits point to the same tree. Their IDs differ because their parents and messages differ. `commit-tree` alone never moves `main`; `update-ref` does that only if the old ID still matches. Neither command stages or checks out files.

## Find a feature

Run `cogit --help` to list implemented commands or `cogit help <command>` for arguments. A nonzero exit does not tell you whether a save reached history. If output failed, [check what was saved](docs/recovery.md#did-the-save-finish) before trying again.

| Goal | Commands |
| --- | --- |
| [Create a repository](docs/repository.md) | `init` |
| [Set a commit identity](docs/config.md) | `config`, `config --global` |
| [Use help and shell completion](docs/cli.md) | `help`, `completions bash`, `completions zsh` |
| [Store and inspect objects](docs/objects.md) | `hash-object` (`hash`), `cat-file` (`cat`), `mktree`, `ls-tree` (`ls`) |
| [Manage tracked paths](docs/tracking.md) | `track`, `forget`, `rm` |
| [Explore Git’s index](docs/staging.md) | `ls-files`, `write-tree`, legacy `pick` / `unpick` |
| [Review changes](docs/status-diff.md) | `cogit` (no arguments), `status` (`st`), `diff`, `diff --cached` |
| [Record a snapshot](docs/commits.md) | `save`, `commit-tree` |
| [Read history and inspect refs](docs/history.md) | `log` (`history`), `show`, `rev-parse` (`rev`), `update-ref` |
| [Edit the last local save](docs/editing-saves.md) | `amend`, `unsave` |
| [Manage branches and tags](docs/branches.md) | `branch`, `branch -m`, `branch -d`, `switch`, `tag` |
| [Integrate independent changes](docs/merge.md) | `merge` |
| [Move or restore one file](docs/restore.md) | `mv`, `restore`, `restore --from` |
| [Reverse a local operation or set work aside](docs/operations.md) | `undo`, `redo`, `shelve`, `unshelve` |
| [Validate storage](docs/check.md) | `check`, `check --full` |
| [Recover an interrupted update](docs/recovery.md) | `recover` |

## Implementation labs in this checkout

Start with the [guided course](docs/course.md). Use the [curriculum map](docs/curriculum.md) to connect each experiment with a prediction, Rust source, Git comparison and review question. See [what was verified](docs/readiness.md) and the separate [human usability study protocol](docs/usability.md).

Use a separate disposable repository for each [lab](docs/internals.md). Start with a question, inspect the data before and after the command, then compare the Rust result with Git:

| Question | Experiment |
| --- | --- |
| Can a cache save work without hiding an edit? | [Index](docs/staging.md): `update-index --stats`, `write-tree --stats`, split index and sparse checkout |
| Can two edit scripts describe the same change? | [Diff](docs/status-diff.md): `diff --algorithm patience`, `diff -M` |
| Which edits can be combined without guessing? | [Conflict stages](docs/staging.md#inspect-a-line-merge): `merge-base --all`, `merge --lines`, `ls-files --stage`, `resolve` |
| What moves when two branches point to the same commit? | [Refs](docs/history.md): `reflog`, `pack-refs`, [annotated tags](docs/branches.md) |
| Can the same ID name loose bytes and a delta? | [Objects](docs/objects.md): `pack`, [read a pack report](docs/internals-pack.md#read-a-pack-report) with `verify-pack -v`, `check --full` |
| Why might an unreferenced blob still matter? | [Reachability](docs/check.md): compare `check --full` with the read-only `gc` preview |
| Where did a saved line come from? | [Trace through moves and merges](docs/internals-blame.md): `blame [REV] -- PATH` |
| Which tree comparisons can a history walk skip? | [History](docs/history.md): `log --path`, `commit-graph write --changed-paths`, `commit-graph verify` |
| What changes when a patch gets a new parent? | [Replay](docs/commits.md#replay-a-change-onto-a-different-parent): `cherry-pick` and linear `rebase` on unpublished practice branches only |

## Compatibility

This checkout implements a subset of Git's storage formats and workflows, not a drop-in replacement for Git. The table describes **current capabilities**, including experiments. For the narrower proposed 1.x boundary, see the [draft compatibility contract](docs/compatibility.md). Before switching binaries, [rehearse on a copy](docs/compatibility.md#rehearse-on-a-copy).

| Area | Supported | Outside the supported scope |
| --- | --- | --- |
| Local transfer | [One branch over pipes](docs/internals-transfer.md), same hash, full history, new or fast-forward only | Network services, untrusted peers, shallow/partial clones, automatic integration, force or deletion |
| Worktree | macOS and Linux; at most 128 path components of up to 255 bytes each; UTF-8 names on macOS, raw names on Linux | Windows, symlinks, submodules, `.git` and `.cogit` path components |
| Files | Arbitrary bytes; regular files (`100644`), executables (`100755`), directories (`40000`) | Filters, LFS, tracking empty directories |
| Objects | [SHA-1 or SHA-256](docs/internals-hash.md) with [conversion to a new directory](docs/internals-convert.md); blobs, trees, commits and annotated tags; loose or [self-contained v2 packs](docs/objects.md) with optional [MIDX v1](docs/internals-midx.md); up to 128 MiB per body | In-place hash conversion, thin packs, automatic maintenance |
| Names | Loose and packed refs or [reftable](docs/internals-reftable.md), lightweight and annotated commit tags, [numeric reflog selectors and expiry](docs/internals-expiry.md), symbolic/unborn/detached HEAD | No backend migration, signing, date selectors or automatic expiry |
| History | Multiple parents, minute offsets, multiline messages, [text blame](docs/internals-blame.md), [single-file and split commit graphs](docs/internals-graph.md#append-a-layer) | Automatic graph maintenance, extra commit headers such as signatures, non-UTF-8 headers, NUL in messages |
| Index | v2/v3, [v4 path compression](docs/internals-index.md#how-does-index-v4-compress-paths), intent-to-add, skip-worktree, conflict stages, cache-tree, split index or [sparse directory entries](docs/internals-sparse.md#sparse-index); [limited ignore rules](docs/staging.md#ignore-rules) | combined split and sparse indexes, assume-unchanged, unknown mandatory extensions |
| Merge | Fast-forward, independent paths, opt-in [rename-aware text merge](docs/internals-merge.md#when-an-edit-follows-a-move) with [recursive bases](docs/internals-merge.md#two-best-bases) | Directory rename inference, conflicted virtual bases, unrelated histories |
| Replay | Single non-merge cherry-pick, linear and [interactive local rebase](docs/internals-interactive.md) | Replaying merges, dropping commits, splitting by hunks |

Worktree updates are **not atomic across files**. If an update stops partway through, stop writing and follow the [recovery guide](docs/recovery.md) before retrying.

## Development and verification

[`rust-toolchain.toml`](rust-toolchain.toml) pins Rust 1.101.0 and its components. [`Cargo.lock`](Cargo.lock) pins dependencies. Install Python 3.11+ and a recent Git with reftable and `git refs verify` (tested with Git 2.54). From the source root, start with these CI checks; the [implementation labs and upgrade](docs/testing.md#test-an-implementation-lab) run separately:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
python3 scripts/check_readme.py
```

See [saving one path in a large repository](docs/save-cost.md) for measurements, trade-offs and a reproducible Git comparison. Use the [testing guide](docs/testing.md) to run a single suite or find the tests for a specific behavior. The [reading list](docs/README.md#further-reading) covers Git formats and implementation tutorials.

## License

[Apache License 2.0](LICENSE)
