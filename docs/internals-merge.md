# Where does a third version come from?

A two-way diff cannot tell a local addition from a remote deletion. A common ancestor tells us which side changed. The simplest safe rule is to reject every path touched by both sides. Run `merge topic` and trace [`combine`](../src/cmd/merge.rs): even two edits separated by a thousand lines are refused. Keep that mode as a control.

## Choose a base, not a date

Imagine two tips both containing `A` and `B`. If `A` reaches `B` by following parents, `B` is redundant even if its timestamp is later. [`best_bases`](../src/cmd/merge.rs) intersects the two ancestor sets and removes **direct** parents of every common commit. This suffices because all ancestors of a common commit are common too. Inspect `merge-base --all main topic` against Git. Criss-cross histories can leave two incomparable answers. Plain `merge` and `merge-base` without `--all` still refuse ambiguity. Like Git's ort strategy, `merge --lines` can build a common snapshot recursively. No common ancestor also stops the merge. For a fast-forward, [generation pruning](internals-graph.md) can settle ancestry before the full intersection.

## Two best bases

Imagine that you and a teammate each integrate the other's change before either sees the other's merge. One merge has parents A and B; the other has B and A. Both A and B are now best ancestors. Choosing A alone misclassifies the change already shared from B as a fresh edit on both tips. Sorting by commit time does not help.

Try this with Git 2.38+ and a configured identity in a fresh directory. Save each branch name **before** the first merge so that the second merge is independent.

```sh
cogit init
printf 0 >left
printf 0 >right
cogit track left right
cogit save root
cogit switch topic
printf A >left
cogit save A
cogit branch saved-a
cogit switch main
printf B >right
cogit save B
cogit branch saved-b
cogit merge --lines saved-a
printf BB >right
cogit save later-b
cogit switch topic
cogit merge --lines saved-b
printf AA >left
cogit save later-a
cogit switch main
g() { git --git-dir=.cogit --work-tree=. "$@"; }
bases=$(cogit merge-base --all main topic | sort)
test "$bases" = "$(g merge-base --all main topic | sort)"
test "$(printf '%s\n' "$bases" | wc -l)" -eq 2
parents="$(g rev-parse main) $(g rev-parse topic)"
expected=$(g merge-tree --write-tree main topic)
cogit merge --lines topic
test "$(g rev-parse 'HEAD^{tree}')" = "$expected"
test "$(g log -1 --format=%P)" = "$parents"
test "$(cat left right)" = AABB
```

[The planner](../src/cmd/merge/recursive.rs) folds candidates in object-ID order. First find the best bases of A and B themselves, recursively if necessary. Here that is `root`. Merge their snapshots against it: the virtual result is `left=A, right=B`. The tips now each change just one file. With three candidates the virtual parent's ancestry is the **union** of the histories folded so far, not the history of the last one. Repeated sorted prefixes reuse a slot. The final commit still has the two real tips as parents, in caller order.

Validate all real input snapshots before synthesizing any content. No intermediate commit, branch, checkout or index is published; a combined blob can remain unreferenced. Git can carry conflict markers through an intermediate merge. cogit refuses such a base rather than invent a single stage 1. Only conflicts at the final tips create a normal session. Missing data, unrelated histories, more than 16 nested consolidation levels or more than 64 distinct virtual merges also stop the operation.

For K virtual merges, the [ancestor search](../src/cmd/merge.rs) can repeat O(K + 1) times. It shares decoded parent lists but still traverses the sets; add each snapshot merge's rename and diff costs. Memory includes the graph and all retained snapshot maps. Reading real trees and validating their blobs can dominate I/O. Run `cargo test --locked --test merge_bases` for [nested and three-base examples](../tests/merge_bases.rs), missing objects, work limits, abort, resolution and undo.

## Combine edits, not line numbers in two different files

[`combine_paths`](../src/cmd/merge/lines.rs) first accepts equal versions and one-sided additions, deletions or edits by object ID and mode. For two changed files, handle the executable bit separately. If necessary, compute two [Myers scripts](internals-diff.md) relative to the **same base**. A repeated line can match at different positions in equally short scripts. Use a line as a separator only if every shortest script on each side matches it at the same position on that side. Between separators, accept identical or one-sided edits. Thus removing one of three identical lines conflicts with changing the first, but not with an edit beyond a stable separator. Inserting before line 2 on one side cannot move a line-8 edit on the other side. Adjacent or overlapping hunks without an unchanged separator are conflicts. Non-UTF-8 or NUL-containing content with different concurrent edits, delete/modify and unlike add/add pairs also require a choice. There is no recursive directory conflict resolution or custom merge driver.

Like Git, an unresolved path can have up to three index records with the same name: 1 = base, 2 = ours, 3 = theirs. A missing side is absent, not an empty blob. Other paths have their merged entry at stage 0. Unlike Git, cogit does **not** install partly merged files or conflict markers. Keep the original checkout clean; use a separate input file for a manual resolution. Disable sparse checkout first.

## When an edit follows a move

Suppose the base contains `story`. One side moves it to `chapter`, the other fixes its last line. A path-only algorithm sees a delete/modify conflict and an unrelated addition. But Git does not store move instructions, even for `mv`: we have to infer a correspondence **twice**, from the same base to each tip, before comparing edits.

1. [Detect file moves](../src/delta_diff/rename.rs) independently. A unique exact ID match works even for binary blobs. Merge ignores empty sources: an unrelated new empty file must not inherit an edit to a deleted file. `diff -M` can still report that exact match. Inexact text matches must be mutual unique best choices scoring at least 50%. Ties stay unmatched. Above 10,000 inexact pairs per side, keep only exact moves. [The diff lab](internals-diff.md) explains why Git's similarity heuristic can differ.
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

With V commits and E edges the set-based fallback uses O((V+E) log V) time and O(V+E) memory plus object decoding. For N total lines and edit distance D, two linear-space shortest scripts and the separator check cost O(N(D+1)). The check scans only diagonals within the script’s insertion and deletion counts. For each file, both sides share a 4,000,000-unit budget for [bounded Myers](../src/delta_diff.rs) work and one unit per separator-check cell. Each band is charged before scanning it: even a simple append can make the band wide. If the budget runs out, the file conflicts rather than relying on an unchecked alignment. At each prefix it tracks the earliest last match from the chosen script among equally short paths. Rejoining that script marks the skipped matches as optional. Memory includes the snapshots, input and output bytes and O(N) line references. Resolution scans and rewrites the logical index for each path, not just three records. Neither conflict checking nor ref publication is free.

From the source root:

```sh
cargo test --locked --test merge --test merge_lab --test merge_renames --test merge_bases
cargo build --release --locked
python3 -B scripts/lab_merge.py target/release/cogit
```

The [tests](../tests/merge_lab.rs) compare best bases, unmerged index bytes and final trees with Git and exercise binary data, interruption, locks and late edits. The [experiment](../scripts/lab_merge.py) uses three commits, one numbered text file and two one-line edits. Median ms of five independent release trials per cell on the [reference host](internals.md), including process startup:

| Lines | Whole-path refusal | Git merge-tree | Line merge + checkout | Conflict stop | Abort |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 4.85 | 15.14 | 52.89 | 15.70 | 14.59 |
| 10,000 | 5.39 | 15.52 | 52.27 | 16.41 | 15.13 |

The first three columns use disjoint edits; the last two use competing replacements. Git's tree-only answer is a correctness oracle, **not** the same work as committing and updating refs, logs, index and files. Neither the fast refusal nor the cheaper detached tree provides the final checkout. The small edit distance and nearly flat timings motivate measuring the diff kernel separately; see [the diff experiment](internals-diff.md). Raw timings: `target/internals/merge.jsonl`.
