# Where does a third version come from?

A two-way diff cannot tell a local addition from a remote deletion. A common ancestor tells us which side changed. The simplest safe rule is to reject every path touched by both sides. Run `merge topic` and trace [`combine`](../src/cmd/merge.rs): even two edits separated by a thousand lines are refused. Keep that mode as a control.

## Choose a base, not a date

Imagine two tips both containing `A` and `B`. If `A` reaches `B` by following parents, `B` is redundant even if its timestamp is later. [`best_bases`](../src/cmd/merge.rs) intersects the two ancestor sets and removes **direct** parents of every common commit. This suffices because all ancestors of a common commit are common too. Inspect `merge-base --all main topic` against Git. Criss-cross histories can leave two incomparable answers. Git's ort strategy can recursively consolidate them; cogit reports both and refuses to integrate without a unique base. No common ancestor also stops the merge. For a fast-forward, [generation pruning](internals-graph.md) can settle ancestry before the full intersection.

## Combine edits, not line numbers in two different files

[`combine_paths`](../src/cmd/merge/lines.rs) first accepts equal versions and one-sided additions, deletions or edits by object ID and mode. For two changed files, handle the executable bit separately. If necessary, compute two [Myers scripts](internals-diff.md) relative to the **same base**. Sort replacement ranges, coalesce identical edits, and copy unchanged slices between them. Inserting before line 2 on one side cannot move a line-8 edit on the other side. Adjacent or overlapping hunks without an unchanged separator are conflicts. Non-UTF-8 or NUL-containing content with different concurrent edits, delete/modify and unlike add/add pairs also require a choice. There is no recursive directory conflict resolution or custom merge driver.

Like Git, an unresolved path can have up to three index records with the same name: 1 = base, 2 = ours, 3 = theirs. A missing side is absent, not an empty blob. Other paths have their merged entry at stage 0. Unlike Git, cogit does **not** install partly merged files or conflict markers. Keep the original checkout clean; use a separate input file for a manual resolution. Disable sparse checkout first.

## When an edit follows a move

Suppose the base contains `story`. One side moves it to `chapter`, the other fixes its last line. A path-only algorithm sees a delete/modify conflict and an unrelated addition. But Git does not store move instructions, even for `mv`: we have to infer a correspondence **twice**, from the same base to each tip, before comparing edits.

1. [Detect file moves](../src/delta_diff/rename.rs) independently. A unique exact ID match works even for binary blobs. Inexact text matches must be mutual unique best choices scoring at least 50%. Ties stay unmatched. Above 10,000 inexact pairs per side, keep only exact moves. [The diff lab](internals-diff.md) explains why Git's similarity heuristic can differ.
2. [Reserve output names](../src/cmd/merge/renames.rs) before merging contents. A destination that is another independent addition or move, or a file/directory collision, stops the operation. Consume the source and destination only once. Otherwise a later path pass could replace a merged file with the original addition.
3. Merge bytes and mode against the original base, at the chosen destination. If both sides chose the same name this works too. Rename/delete needs stage 1 and the surviving stage at the **new** name. Two destinations need the old stage 1 and separate stage 2 and 3 names. If disjoint edits can combine, both candidates get the combined bytes. If they overlap, cogit keeps each side's version rather than generating marker blobs.

Try this in a separate empty practice directory with a configured identity (Git 2.38+ for `merge-tree --write-tree`):

```sh
cogit init
printf 'one\ntwo\nthree\nfour\nfive\n' >story
cogit track story
cogit save base
cogit switch topic
cogit mv story chapter
cogit save move
cogit switch main
printf 'one\ntwo\nthree\nfour\nFIVE\n' >story
cogit save edit
g() { git --git-dir=.cogit --work-tree=. "$@"; }
expected=$(g merge-tree --write-tree main topic)
cogit merge --lines topic
test "$(g rev-parse 'HEAD^{tree}')" = "$expected"
test ! -e story
test "$(tail -1 chapter)" = FIVE
```

Run `cargo test --locked --test merge_renames` for [the Git oracle](../tests/merge_renames.rs). For conflicts it runs Git's actual merge in an independent repository and compares `ls-files -u -z`, not just diagnostics. The ordered snapshot maps take O(P log P) path work and O(P) entries for P names with bounded lengths. Similarity can require a quadratic number of comparisons before the cap. It reads candidate contents and keeps destination line signatures in memory; exact matches avoid that extra I/O. No hidden rename log needs to survive a crash. Default `merge` stays conservative; replay still applies changes by original path.

## Observe a conflict

Start in an empty, initialized disposable cogit repository with an identity:

```sh
printf 'title\nmiddle\nend\n' >story
cogit track story
cogit save root
cogit switch topic
printf 'remote\nmiddle\nend\n' >story
cogit save incoming
cogit switch main
printf 'local\nmiddle\nend\n' >story
cogit save local
g() { git --git-dir=.cogit --work-tree=. "$@"; }
test "$(cogit merge-base main topic)" = "$(g merge-base main topic)"
if cogit merge --lines topic; then exit 1; fi
cogit ls-files --stage
test "$(cogit ls-files -u)" = "$(g ls-files -u)"
test "$(g ls-files -u | wc -l)" -eq 3
printf 'both\nmiddle\nend\n' >answer
cogit resolve story --file answer
tree=$(g write-tree)
cogit merge --continue
test "$(g rev-parse 'HEAD^{tree}')" = "$tree"
cmp story answer
g cat-file commit HEAD
```

Alternatively `resolve story --take ours`, `--take theirs` or `--take delete` selects a whole path. The [session record](../src/cmd/merge/session.rs) saves the branch, both tips and checksums of the two permitted index states before replacing stages. `merge --abort` restores the original logical index without deleting edits. On continuation a new commit records ours first, theirs second. Before updating files, record its ID and reset to the original index under a guard. The normal [checkout journal](../src/workspace.rs) then covers the operation, including undo. If interrupted, follow `recover` for a pending **worktree** journal first, then retry `merge --continue` or `merge --abort`. An already published merge is not aborted: use `undo`. A stale tip, unrelated index or dirty destination is not permission to overwrite it.

## Compare cost and correctness

With V commits and E edges the set-based fallback uses O((V+E) log V) time and O(V+E) memory plus object decoding. For N total lines and edit distance D, two linear-space shortest scripts cost O(N(D+1)); sorting H edits costs O(H log H). Memory includes the snapshots, input and output bytes and O(N) line references. Resolution scans and rewrites the logical index for each path, not just three records. Neither conflict checking nor ref publication is free.

From the source root:

```sh
cargo test --locked --test merge --test merge_lab --test merge_renames
cargo build --release --locked
python3 -B scripts/lab_merge.py target/release/cogit
```

The [tests](../tests/merge_lab.rs) compare best bases, unmerged index bytes and final trees with Git and exercise binary data, interruption, locks and late edits. The [experiment](../scripts/lab_merge.py) uses three commits, one numbered text file and two one-line edits. Median ms of five independent release trials per cell on the [reference host](internals.md), including process startup:

| Lines | Whole-path refusal | Git merge-tree | Line merge + checkout | Conflict stop | Abort |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 4.85 | 15.14 | 52.89 | 15.70 | 14.59 |
| 10,000 | 5.39 | 15.52 | 52.27 | 16.41 | 15.13 |

The first three columns use disjoint edits; the last two use competing replacements. Git's tree-only answer is a correctness oracle, **not** the same work as committing and updating refs, logs, index and files. Neither the fast refusal nor the cheaper detached tree provides the final checkout. The small edit distance and nearly flat timings motivate measuring the diff kernel separately; see [the diff experiment](internals-diff.md). Raw timings: `target/internals/merge.jsonl`.
