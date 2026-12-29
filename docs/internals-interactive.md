# Edit the replay order without editing the checkout

Changing a commit's parent changes its ID. Reordering two saved trees directly would also discard changes made by the new parent. Instead, identify the patch relative to each original parent and replay it onto the previous result. [Linear replay](internals-replay.md) already does that; interactive rebase makes the queue editable and adds stops.

**Only rewrite unpublished local history.** Back up the worktree and the entire `.cogit` directory. cogit has no remote tracking guarantee: `--unpublished` is your explicit assertion, not a discovery mechanism. Use a clean, fully populated branch and an unused filename for the plan. Do not start a new operation or change CLI versions while stopped.

## Reorder, combine and split

In a fresh disposable directory with a configured identity, make three independent changes. Predict the final tree and number of commits before running the second half.

```sh
cogit init
printf root >root
cogit track root
cogit save initial
cogit switch work
printf A >a
cogit track a
cogit save alpha
printf B >b
cogit track b
cogit save beta
printf C >c
printf D >d
cogit track c d
old=$(cogit save pair)
g() { git --git-dir=.cogit --work-tree=. "$@"; }
tree=$(g rev-parse 'HEAD^{tree}')
cogit rebase --plan main >original-plan
# The same edits could be made by hand. Keep the header and full IDs.
awk 'NR==1 {print} NR==2 {sub(/^pick /,"fixup "); a=$0} NR==3 {print; print a} NR==4 {sub(/^pick /,"edit "); print}' original-plan >todo
cogit rebase main --todo todo --unpublished
test "$(cogit rev-parse HEAD)" = "$old"
cogit rebase --continue --split c -m gamma
test "$(cogit rev-parse HEAD)" = "$old"
cogit rebase --continue -m delta
test "$(g log --reverse --format=%s main..HEAD)" = $'beta\ngamma\ndelta'
test "$(g rev-parse 'HEAD^{tree}')" = "$tree"
test "$(g rev-parse refs/cogit/backup/$old)" = "$old"
cogit undo
test "$(cogit rev-parse HEAD)" = "$old"
cogit redo
test "$(g rev-parse 'HEAD^{tree}')" = "$tree"
```

`beta` now includes `alpha`, but the old `pair` became two commits. All changes were independent so the tree is identical. That is not a requirement of reordering: dependent changes may conflict. Inspect both the tree and the parent chain.

## Read the sequencer

- [Plan](../src/cmd/replay/interactive.rs): `--plan BASE` prints a header tied to the branch, original tip and destination. It does not start a session. `--todo FILE --unpublished` reads a UTF-8 worktree file, not a shell script. Preserve the header, put every listed ID exactly once and use `pick`, `fixup` or `edit`. A leading fixup, omitted ID, unknown command or stale header is an error. No implicit drop, editor invocation, merge replay or arbitrary command execution.
- [Apply](../src/cmd/replay.rs): a pick replays the original patch. An unchanged prefix can retain its IDs. A fixup folds its tree into the previous result, keeping the previous message, parents and author. An edit stores the resolved tree and lists remaining paths. `--continue --split PATH... -m MESSAGE` takes a nonempty **proper subset** of those changes, including deletions. Repeat or finish with `--continue [-m MESSAGE]`. Splits are by whole paths, not hunks. New parts retain the patch author; newly created commits use the current committer.
- **Conflict is not an edit stop.** For a conflict, use `rebase --continue --file PATH` for one path, or `--take ours|theirs|delete` for every conflict in that patch. Ours is the new parent. Resolving an `edit` still leaves an edit stop. Unlike Git's usual interactive workflow, the physical index and working files are not a scratchpad. Keep them clean.
- [Publish](../src/workspace.rs): only the final checkout moves the branch. A checksummed replay plan checkpoints the pending order and private results. `rebase --abort` discards unpublished progress, not the working files; a moved tip or dirty checkout stops it. A completed rewrite has a backup ref and one undo entry. A no-op does not invent one. If interrupted with a worktree journal, follow [recovery](recovery.md) first. A ready plan can retry publication with `rebase --continue` alone. If already published, finish cleanup and use `undo`, not abort. Private objects may remain unreferenced after an abort.

## Costs and checks

For K commits, planning adds O(K) expected set work, plus reading the plan bytes and commit subjects. Reordering does not avoid [per-patch merge costs](internals-replay.md#6-work-memory-and-io). Each extra split can expand two snapshots and write a tree and commit. Rewriting the remaining queue at every stop can write O(K²) IDs in total. Memory includes the queue, plan text, current snapshots and diff buffers, not one checkout per stop.

Run `cargo test --locked --test interactive_rebase`. The [oracle](../tests/interactive_rebase.rs) uses an independent Git repository and fixed identities and dates to compare the actual rewritten IDs, authors, trees, parents, messages and index. Other tests exercise conflicts, locks, damaged or stale inputs, and simulated interruptions between publication steps.
