# How can the same change have a different commit ID?

[Internals](internals.md) · [Editing local saves](editing-saves.md) · [Undo](operations.md) · [Recovery](recovery.md)

## 1. Motivation: move a change, not a branch

Suppose `main` gained `M` while `topic` gained `A` and then `B`. On `main`, `cogit cherry-pick topic` asks for **only the change from A to B**. On `topic`, `cogit rebase main` asks for **both changes in order**, starting at `M`.

```text
original       R---M              cherry-pick    R---M---B'
                \                                 \
                 A---B                             A---B

rebase         R---M---A'---B'    (starting again from the original)
                \
                 A---B            (still reachable through the backup)
```

Use rebase only on unpublished history. cogit cannot know who else relies on the old IDs.

## 2. The naive approach

Move the branch to `B`, or copy `B`'s tree and give it parent `M`. The first brings along `A` and drops `M` from the branch's ancestry. The second keeps `M` in the graph but can silently discard its files. Neither expresses “apply just this change.”

## 3. What can go wrong?

A commit stores a snapshot, not editing instructions. If `A` added `extra` and `B` changed only `note`, cherry-picking `B` should not add `extra`. If `M` changed another line of `note`, that line must survive too. If both changed the same line, there may be no unique answer. Publishing each successful step also leaves a half-rebased branch if a later step conflicts. Rolling back by copying the old tree could overwrite edits made during the pause.

## 4. Git's method: replay relative to the old parent

[Git cherry-pick](https://git-scm.com/docs/git-cherry-pick) uses a three-way merge. For `B` above the **base** is `A`, **ours** is `M`, and **theirs** is `B`. The base is the selected commit's parent, not necessarily the graph merge base of `M` and `B`. For a root commit use the empty tree. [Git rebase](https://git-scm.com/docs/git-rebase) selects commits to replay and uses the result of each step as the next destination. During a rebase, **ours is the new base plus completed patches**, not the original topic checkout.

A normal replay keeps the original author, author date and message. The new commit records the merged tree, destination parent and current committer and date. These are all part of the [commit bytes](../src/object/commit.rs). A different parent alone changes the ID, even if the tree is identical. No original object is edited. If the change is already present or a resolution leaves no difference from the new parent, CoGit keeps the empty commit and reports the source and result IDs on stderr. A later conflict can still stop the plan before publication; check `HEAD` separately.

## 5. How cogit stops and resumes

- [Plan and run](../src/cmd/replay.rs): a pick queues one ID. Rebase collects the target's reachable commits, then walks local parents back to the first common commit. It pushes newest first and pops oldest first. The plan records IDs rather than resolving branch names again on each step.
- [Expand snapshots](../src/snapshot.rs) and [merge paths and lines](../src/cmd/merge/lines.rs): take an identical result or the only changed side directly. For competing text edits, compare both scripts in base-line coordinates. Identical edits apply once; distinct touching or overlapping ranges conflict. Clean entries use stage 0; unresolved entries use stages 1/2/3 for available base/ours/theirs versions. **Replay keeps those stages in memory**, not in the on-disk index. It writes trees and commits as it goes, but does not check out intermediate commits.
- On conflict, [save a checksummed record](../src/cmd/state.rs) in `.cogit/replay-state`. HEAD, the index and working files stay put. Other workspace writers are blocked. Run the same command with `--continue` and one of `--take ours`, `--take theirs` or `--take delete` to resolve all conflicts in **this patch only**. For one conflict, `--continue --file PATH` supplies bytes and mode from a separate file in the worktree. Leave tracked files clean. `--abort` discards an unpublished plan, not local edits. A different branch, moved tip or damaged record prevents continuation.
- [Publish once](../src/workspace.rs): check the checkout again, lock and compare refs, refuse untracked obstructions, [back up the old tip](../src/refs.rs) at `refs/cogit/backup/<old-id>`, then use the checkout journal and [one undo entry](../src/workspace/operations.rs). This is recoverable, not an atomic filesystem transaction.

After resolving the last conflict, cogit saves a **ready** plan with the final ID before checkout. If another writer holds the branch lock, wait for it to finish, then retry `--continue` without supplying the resolution again. A new `--file` or `--take` at this point is rejected rather than silently ignored. If the tip was already installed but cleanup was interrupted, continuation just removes the matching record. Use `undo`, not `--abort`, to reverse a completed operation. If a worktree recovery journal remains, follow [recovery](recovery.md) first. Never remove another writer's locks or discard a damaged record.

## 6. Work, memory and I/O

For `V` upstream commits, `E` parent edges and `K` local commits, rebase planning takes expected O(V + E + K) graph work. The visited set holds V IDs, the traversal stack at most E + 1 IDs and the plan K pending IDs. A pick skips the graph walk.

With bounded path lengths and depth, each patch needs O(F log(F+1)) ordered-map and sorting work for `F` distinct paths, plus object decoding, hashing, compression and line merging. The [Myers searches](internals-diff.md) on competing text edits cost O(N(D+1)) line comparisons per side for combined line count N and edit distance D, plus sorting the edits. During replay the plan and current snapshots take O(K + F) entries, not K complete snapshots. Allow additional space for blob buffers and O(N) diff workspace.

Even a one-file change expands three trees and verifies their blobs. Writing the result checks its blobs again. For 32 unchanged-size files of 64 bytes each that is **8,192 logical blob bytes per patch** across those four passes alone, excluding checkout, object headers and any line merges. Repeated conflicts can cause repeated work and plan writes. Only the final checkout writes working files, but even aborted runs can leave unreferenced objects.

Release CLI on macOS arm64, Rust 1.101.0. Each sample started with a fresh flat 32-file repository as above. `main` changed `f01` once; `topic` changed `f00` once per commit. Medians of five runs after one warm-up per case, including process startup but excluding fixture setup, with peak child RSS from `wait4`:

| Clean operation | Elapsed ms | Peak RSS bytes |
| --- | ---: | ---: |
| Cherry-pick one commit | 69.97 | 4,866,048 |
| Rebase one commit | 70.37 | 4,898,816 |
| Rebase ten commits | 203.27 | 5,111,808 |

These are local observations, not a speed comparison with Git. The OS reported zero block operations in these samples; logical reads do not measure physical disk traffic. Reproduce with `python3 -B scripts/lab_checkout.py target/release/cogit` from the source root after a release build. Raw local log: `target/internals/checkout.log`.

## 7. Compare with Git

From the source root, run this in a shell. It creates a private empty repository and configures its identity. Here `A` changes `note` and `B` adds `extra`. The cherry-pick takes only `B`; after undo, the rebase starts with `A`, so the conflict on `note` is intentional. Git only inspects this fixture.

```sh
cargo build --locked --release
(
  set -eu
  bin=$PWD/target/release/cogit
  lab=$(mktemp -d)
  trap 'rm -rf -- "$lab"' EXIT
  trap 'exit 1' HUP INT TERM
  mkdir "$lab/home" "$lab/work"
  cd "$lab/work"
  env -i PATH="$PATH" HOME="$lab/home" GIT_CONFIG_NOSYSTEM=1 GIT_ATTR_NOSYSTEM=1 LC_ALL=C BIN="$bin" sh <<'LAB'
set -eu
c() { "$BIN" "$@"; }
g() { git --git-dir=.cogit --work-tree=. "$@"; }
c init
c config user.name 'Replay Lab'
c config user.email replay@example.org
export GIT_AUTHOR_DATE='@900000000 -0430' GIT_COMMITTER_DATE='@950000000 +0000'
printf 'base\n' >note
c track note
c save root
c switch topic
printf 'topic\n' >note
c save 'change note'
printf 'added\n' >extra
c track extra
old=$(c save 'add extra')
c switch main
printf 'main\n' >note
main=$(c save 'upstream')
export GIT_COMMITTER_NAME=Integrator GIT_COMMITTER_DATE='@1000000000 +0200'
c cherry-pick topic
test "$(cat note)" = main
test "$(cat extra)" = added
g cat-file commit HEAD
c undo
test "$(g rev-parse HEAD)" = "$main"
test ! -e extra
c switch topic
if c rebase main; then echo 'expected a conflict' >&2; exit 1; fi
test "$(g rev-parse HEAD)" = "$old"
test "$(cat note)" = topic
test -f .cogit/replay-state
printf 'main and topic\n' >answer
c rebase --continue --file answer
test "$(cat note)" = 'main and topic'
test "$(g rev-parse HEAD^^)" = "$main"
test "$(g rev-parse "refs/cogit/backup/$old")" = "$old"
g log --pretty=raw main..HEAD
g cat-file commit "$old"
g fsck --strict
LAB
)
cargo test --locked --test replay
```

The [integration tests](../tests/replay.rs) also run native `git cherry-pick` and `git rebase` in **independent** repositories. With fixed, distinct identities and dates, they compare the original commit bytes, every new ID, parent, tree, author, committer, message and final index. That is a stronger check than comparing just the final files. Git is not invoked by the implementation.

## 8. Limits of the comparison

Git normally exposes conflicts in the checkout and index, and accepts staged resolutions. cogit instead recomputes the stopped merge from saved IDs. It requires a committed local branch, a clean index and clean tracked files. It does not select a mainline for a merge pick, replay a local merge, rebase unrelated histories, or detect equivalent patches to skip. Use the [interactive mode](internals-interactive.md) to change order or split a commit, even on its existing base. In plain mode an already-based series is refused; if the target is ahead with no local commits, the branch can advance without creating new commits. Binary conflicts and ambiguous edits need explicit choices. There is no rename-aware replay. Backups retain old data; rewriting is not erasure.
