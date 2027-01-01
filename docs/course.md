# Learn Git by following a save through Rust

Start with a question you can answer by looking at a file: **which bytes will I get back?** Then follow those bytes into a snapshot, through a rewrite and across a repository boundary. You can do the first exercise without reading Rust.

## First save and rescue

1. [Set up a practice directory](README.md#set-up-a-practice-directory), [initialize it](repository.md) and [set an identity](config.md). Use disposable files only. The **worktree** is what you edit, the **index** records tracked paths and selected versions, and **HEAD** tells you which commit you're on.
2. Write two short recipes. [Track](tracking.md) only the first, change its title, then predict what `cogit save menu` will include. Inspect `cogit` and `cogit diff` before saving. Compare the [saved tree](commits.md) with both files. Expect the new title and no second recipe. Unlike `git add`, `track` doesn't freeze the bytes. An explicit [pick](staging.md) does.
3. Track the second recipe, edit both and save just the first by path. Check which change remains pending. Now remove the **saved, unchanged** first file in this exercise. Before another save, [restore it](restore.md) from the index. Check the title and confirm the second recipe is untouched.
4. For a mistaken local operation, inspect `cogit context` and [preview undo](operations.md) before changing anything. For an **unfinished worktree update**, stop writers, back up everything including `.cogit` and follow [recovery](recovery.md) instead. Finish with [integrity checks](check.md). A valid repository can still contain the wrong recipe: compare the text too.

To run that exercise in a fresh temporary directory from the source root, use `python3 scripts/check_internals.py --only course`. The runner sets the practice identity for you. The example moves one file aside so you can compare it with the restored copy.

```sh
cogit init
printf 'Soup\n' >first
printf 'Tea\n' >second
cogit track first
printf 'Hot soup\n' >first
cogit
cogit diff
cogit save menu
g() { git --git-dir=.cogit --work-tree=. "$@"; }
test "$(g ls-tree --name-only HEAD)" = first
test "$(g show HEAD:first)" = 'Hot soup'
cogit track second
printf 'Cold soup\n' >first
printf 'Mint tea\n' >second
cogit save lunch first
test "$(g ls-tree --name-only HEAD)" = first
test "$(g show HEAD:first)" = 'Cold soup'
mv first aside
cogit restore first
cmp aside first
test "$(cat second)" = 'Mint tea'
cogit context
cogit undo --preview
cmp aside first
cogit check --full
g fsck --strict
```

**Self-check:** Which Git checks show that `lunch` saved `Cold soup` but omitted `second`? Which comparisons show that restore brought back the right bytes without disturbing `Mint tea`? Next, predict what stays on disk and what gets saved in the [A/B staging exercise](../README.md#commit-what-you-staged). Use the [Rust selection logic](../src/stage.rs) to explain why picking A differs from tracking `first`.

## How to use each chapter

Use the [lab map](lab-map.md) to choose a question or find a Rust file. Use the matching checkout and the [development prerequisites](../README.md#development-and-verification), plus Bash. Read the linked lab before running its shell examples. From the checkout root, `python3 scripts/check_internals.py --only index` builds the CLI and runs the chapter in temporary fixtures. Replace `index` with the linked chapter name below. For manual runs, follow the [lab setup](internals.md#source-tours-and-experiments); never experiment on your working repository.

Read the first bullet and make your prediction before revealing **Observe** and **Recover**. Record an actual ID, line or count beside your prediction. The Git commands below are comparison points; use the lab's repository arguments, not plain Git in the source checkout. For failure cases, inspect the [focused tests](testing.md#test-an-implementation-lab) rather than damaging a repository.

## From files to snapshots

### 1. Index hints

- After the first save exercise, predict which directories need new trees after you pick one edit. Run [index](internals-index.md).
- **Observe:** Unchanged subtrees can be reused. Compare [cache decisions](../src/index/cache.rs) with Git `write-tree`: the tree ID matters, not how many writes it took.
- **Recover:** If timestamps are inconclusive, compare bytes. **Review:** Why can't file size alone establish equality?

### 2. Split index

- After 1, predict whether the small index file alone lists every path. Run [split](internals-split.md).
- **Observe:** Applying replacements and deletions to the shared base restores the full list. Compare the [reader](../src/index/split.rs) with Git `ls-files --stage`.
- **Recover:** Restore a missing base with its matching index from backup. **Review:** Why must a deletion leave the other slot numbers intact?

### 3. Sparse checkout

- After 1, predict whether saving a visible edit deletes hidden files. Run [sparse](internals-sparse.md).
- **Observe:** Skipped paths survive in the tree. Match the [transition](../src/index/sparse.rs) to Git `ls-files -t` and its `S` marker.
- **Recover:** Preserve any unexpected file at a skipped path before disabling sparse checkout. **Review:** How does this absence differ from the missing recipe?

### 4. Line edits and moves

- After [diff basics](status-diff.md), predict whether turning on move detection changes the snapshot. Run [diff](internals-diff.md).
- **Observe:** A delete/add pair can display as a rename. Compare [candidate matching](../src/delta_diff/rename.rs) with Git `diff -M`.
- **Recover:** For tied candidates, inspect both blobs rather than assuming a move. **Review:** Can two different edit scripts produce the same file?

### 5. Line origins

- After 4, predict which lines a pure rename introduces. Run [blame](internals-blame.md).
- **Observe:** Older lines retain their original commit and path. Compare the [parent walk](../src/cmd/blame.rs) with Git `blame --line-porcelain` at HEAD.
- **Recover:** If results differ, pin both readers to the same commit before comparing. **Review:** Why might today's line number differ from the original one?

### 6. Three-way merge

- After 4 and [branching](branches.md), predict what happens when both sides replace the same line differently. Run [merge](internals-merge.md).
- **Observe:** In the `story` conflict, the index holds base, ours and theirs instead of a resolved file. Match the [line merge](../src/cmd/merge/lines.rs) to Git `ls-files -u`.
- **Recover:** Resolve and continue, or abort the paused merge. **Review:** What information does the base add to a two-way diff?

**Self-check:** Before [replay](#14-replay), sketch the three index entries Git reports for `story`. Label each by its role in the Rust merge. When replay pauses on `note`, check whether the conflict appears in the same place. What would you inspect before choosing to continue or abort?

## Names and storage

### 7. References and tags

- After [history](history.md), predict whether an annotated tag and its target share an ID. Run [refs](internals-refs.md).
- **Observe:** The tag has its own ID. Compare [tag encoding](../src/object/tag.rs) with Git `show-ref -d`, which also lists the final target.
- **Recover:** If names collide, inspect fully qualified refs before updating either. **Review:** Which ID changes if only the tag message changes?

### 8. Reflog expiry

- After 7, predict the fate of a movement exactly at the cutoff. Run [expiry](internals-expiry.md).
- **Observe:** The boundary record survives. Trace the [cutoff rule](../src/refs/reflog/expire.rs), then check that Git `rev-parse 'main@{1}'` still finds the first commit.
- **Recover:** Preview first. After interruption preserve both copies and locks; `recover` cannot undo expiry. **Review:** Can an older numeric selector change meaning without a branch moving?

### 9. Reftable

- After 7–8, predict whether compacting the tables moves a branch. Run [reftable](internals-reftable.md).
- **Observe:** Fewer tables describe the same live names. Compare the [stack publisher](../src/refs/reftable/stack.rs) with Git `show-ref` before and after.
- **Recover:** On an inconsistent stack, stop and preserve the manifest and all tables. **Review:** Why can't you find every branch by scanning loose files?

### 10. Packs and deltas

- After [objects](objects.md), predict whether compression changes a blob ID. Run [pack](internals-pack.md).
- **Observe:** Reconstructed bytes yield the original ID. Compare the [delta reader](../src/pack/delta.rs) with Git `verify-pack` and `cat-file`.
- **Recover:** Keep both pack and index on verification failure; restore a verified pair from backup. **Review:** Why might one object need another to be readable?

### 11. Multi-pack lookup

- After 10, predict how many lookup rows two copies of one ID need. Run [midx](internals-midx.md).
- **Observe:** One row points to one copy. Compare [location selection](../src/pack/midx.rs) with Git `multi-pack-index verify`.
- **Recover:** Verify the underlying pairs before rebuilding a stale map. **Review:** Does one successful read prove all copies are sound?

### 12. Garbage collection

- After 7 and 10, predict whether a shelved edit outside HEAD survives collection. Run [gc](internals-gc.md).
- **Observe:** The shelf remains usable. Compare [operation roots](../src/workspace/gc_roots.rs) with Git `fsck`, which doesn't read cogit's undo records.
- **Recover:** If a journal is pending, resolve the interruption before retrying a preview. **Review:** Why isn't a Git dangling-object report permission to delete?

## History, formats and transfer

### 13. Commit graphs

- After 6, predict whether adding a commit after building a graph can hide it from path history. Run [graph](internals-graph.md).
- **Observe:** The new change remains visible. Compare the [walk](../src/graph.rs) with Git `log` without its graph cache.
- **Recover:** Check suspect results against a full walk before rebuilding the graph. **Review:** Why is a false positive less dangerous than a missed change?

### 14. Replay

- After 6, predict what happens to `note` when the rebase stops. Use unpublished history only. Run [replay](internals-replay.md).
- **Observe:** The checkout stays put. Compare the [sequencer](../src/cmd/replay.rs) with Git `rebase`, which exposes conflicts in the index.
- **Recover:** Continue with a resolution or abort the unpublished plan. **Review:** Why does changing only a parent change a commit ID?

### 15. Interactive replay

- After 14, predict when the branch moves during a split. Run [interactive](internals-interactive.md) on unpublished work only.
- **Observe:** Private intermediate commits precede the final branch update. Compare the [plan](../src/cmd/replay/interactive.rs) with Git `rebase -i` and inspect parents with `cat-file`.
- **Recover:** Regenerate a rejected stale plan against the current tip. **Review:** Why require every original ID exactly once?

### 16. Object formats

- After 1 and 10, predict which fields grow when an ID goes from 20 to 32 bytes. Run [hash](internals-hash.md).
- **Observe:** Blob contents stay fixed while tree entries widen. Compare [typed IDs](../src/object/id.rs) with Git `rev-parse --show-object-format`.
- **Recover:** On a format mismatch, check repository selection; don't relabel stored objects. **Review:** Why doesn't every pack offset grow too?

### 17. Repository conversion

- After 9 and 16, predict whether a round trip restores the initial commit ID. Run [convert](internals-convert.md).
- **Observe:** The original tip ID returns after conversion back. Compare [object translation](../src/convert/objects.rs) with Git `fsck --strict` and the recorded tip.
- **Recover:** If publication is uncertain, keep the original and verify the destination separately. **Review:** Why translate parent IDs but leave ID-like message text alone?

### 18. Protocol and capstone

- After 7, 10, 14 and 16, predict which local name changes on fetch. Run [transfer](internals-transfer.md) with a trusted local bare peer.
- **Observe:** Fetch updates `refs/remotes/origin/<branch>` without moving HEAD or editing files. Match the tracking ID written by the [protocol client](../src/transport.rs) to Git `rev-parse main` on the peer.
- **Recover:** If push confirmation is lost, list the peer's refs again before deciding whether to retry. **Review:** Which side chooses the commit and which name receives it?

**Final practice:** Repeat the capstone with your own disposable file. Predict when `drink` will appear. Use the restored copy and Git’s parent ID to show that replay kept your text and built on the peer’s commit. After the successful push, explain why the peer tip and local tracking ID still differ. Which Rust operation brings them back into agreement?

**Limits:** Use only a trusted local bare peer. Check [which names each command moves](internals-transfer.md#scope-and-prerequisites) before publishing. These exercises don't cover network services or untrusted inputs. See [readiness](readiness.md) for scope and [usability](usability.md) for a separate human study protocol. Passing a lab doesn't measure how easily someone learns the workflow.
