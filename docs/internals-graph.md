# Walking history without losing commits

[Internals guide](internals.md) · [History commands](history.md) · [Integration tests](../tests/graph.rs)

**Need.** A merge can reach its oldest parent in a single step down one lane and in ten down another. We want to print that parent *after* both lanes, ask whether one tip contains another and find changes to a directory without opening thousands of unrelated trees. None of those answers may depend on the presence of an index.

## Try it and verify the answers

Run from the source root. The subshell uses a disposable worktree and home, writes no user settings, and removes both even on failure. Git is a test oracle, not a subprocess of cogit.

```sh
cargo build --locked
(
  set -eu
  bin="$PWD/target/debug/cogit"
  lab=$(mktemp -d)
  trap 'rm -rf "$lab"; test ! -e "$lab"' EXIT
  trap 'exit 1' HUP INT TERM
  mkdir "$lab/home" "$lab/work"
  cd "$lab/work"
  export HOME="$lab/home" GIT_CONFIG_NOSYSTEM=1
  export GIT_AUTHOR_NAME=Lab GIT_COMMITTER_NAME=Lab
  export GIT_AUTHOR_EMAIL=lab@example.org GIT_COMMITTER_EMAIL=lab@example.org
  export GIT_AUTHOR_DATE='2000-01-02T03:04:05+00:00' GIT_COMMITTER_DATE='2000-01-02T03:04:05+00:00'
  "$bin" init
  mkdir src
  echo one >src/file; echo other >noise
  "$bin" track src noise
  "$bin" save first
  echo changed >noise; "$bin" save unrelated
  "$bin" log --oneline -- src >"$lab/full"
  "$bin" commit-graph write --reachable --changed-paths
  "$bin" commit-graph verify
  oracle() { env -i PATH="$PATH" HOME="$HOME" GIT_CONFIG_NOSYSTEM=1 git --git-dir=.cogit --work-tree=. "$@"; }
  oracle commit-graph verify
  "$bin" log --topo-order --oneline --path src >"$lab/indexed"
  cmp "$lab/full" "$lab/indexed"
  echo two >src/file; "$bin" save later
  "$bin" log --oneline -- src/file >"$lab/stale"
  oracle -c core.commitGraph=false log --format='%H %s' -- src/file >"$lab/git"
  cmp "$lab/stale" "$lab/git"
  cat "$lab/stale"
)
```

Expect `later`, then `first` with their full IDs. The graph predates `later` and `unrelated` did not change `src`. For an example where breadth-first and topological orders differ, run `cargo test --locked --test graph unequal_lanes`.

## Naive walk and topological order

A queue and a seen set give the existing breadth-first `log`, not a topological sort. Commit dates are no substitute: clocks can disagree. [Git's `--topo-order`](https://git-scm.com/docs/git-rev-list#Documentation/git-rev-list.txt---topo-order) also aims not to intermix parallel lines. [cogit's log](../src/cmd/log.rs) promises only the edge constraint: every child before every parent. [Kahn's algorithm](../src/graph.rs) counts incoming child edges, emits a ready commit, then decrements each parent's count in recorded order. A parent enters the queue exactly when the count reaches zero. A single starting revision makes this deterministic. The existing `--graph` lane drawing has its own tie policy.

For **V** reachable commits and **E** parent edges, the traversal and queue sort take expected O(V + E) work plus object decoding and output. Both read all V commits. Topological output retains the commits, including messages, and O(V + E) topology in memory. Ordinary log can discard a commit immediately. Both buffer output so missing parents fail rather than truncate history silently.

## Git's graph and the ancestry shortcut

Without generation numbers, a negative ancestor query can exhaust the entire DAG. In [Git's commit-graph design](https://git-scm.com/docs/commit-graph), a root has topological level 1; a child has `1 + max(parent levels)`. Every step to a parent strictly decreases this number. After testing equality, we can stop a lane whose current level is at or below the proposed ancestor's. This does **not** prove reachability in the opposite case. Unknown levels, including new commits on top of an old graph, cannot justify pruning.

The [codec](../src/graph/format.rs) implements the [single-file Git format](https://git-scm.com/docs/commit-graph-format) in `.cogit/objects/info/commit-graph`. `CGPH` v1, SHA-1 or SHA-256, big-endian offsets and a terminating table entry delimit these chunks:

* `OIDF` counts IDs cumulatively by first byte; `OIDL` sorts the 20- or 32-byte IDs. Parent positions index that list, not walk order.
* `CDAT` is 36 or 48 bytes per commit: tree ID, two parent slots and one packed 30-bit level / 34-bit committer timestamp. `0x70000000` means no parent. For an octopus merge, the high bit in slot two points into `EDGE`, where the last parent has its high bit set.
* `BIDX` stores cumulative filter byte counts, excluding the 12-byte header of `BDAT`. Both chunks are optional. `write` without `--changed-paths` builds only the topology.

`commit-graph write` walks HEAD and refs, calculates levels in reverse topological order and publishes a full replacement by lock and rename. It does not alter refs, staging or history. The merge-facing API is `cogit::graph::is_ancestor(&repo, ancestor, descendant) -> io::Result<bool>`, inclusive of equality. For repeated queries use `CommitGraph::read(&repo).unwrap_or_default()` and `.ancestry(&repo, ancestor, descendant)`; `found`, `visited` and `pruned` describe the DFS. `CommitGraph::default()` forces full traversal. The walk follows actual commit parents, not cached edges. Negative results also validate the proposed ancestor object separately.

## Append a layer

A full rebuild renumbers the entire ID list when a new ID sorts near the beginning. A split graph leaves each earlier list in place. Under `objects/info/commit-graphs/`, `commit-graph-chain` lists layer hashes oldest first. Each `graph-<hash>.graph` has a local sorted ID list. A parent position refers to the **concatenation** of those lists, not a global sort. If the bottom layer has 40 rows, position 40 is row zero of the next layer. `BASE` records the ordered hashes below it. Extra-edge, filter and overflow offsets stay local to the file.

1. Run `cogit commit-graph write --split --changed-paths` in an isolated repository containing commits. Add a save, run it again and inspect the two lines of the chain. Compare `cogit commit-graph verify --split` with `git --git-dir=.cogit --work-tree=. commit-graph verify`.
2. [The writer](../src/graph/storage.rs) validates the existing layers and indexes only the new frontier. An unchanged tip does not require an empty layer. A single-file graph can become the bottom layer. If corrected dates are available throughout, the writer carries them forward using `GDA2` and `GDO2` for large offsets. Ancestry pruning still uses topological levels. Filters can be absent from individual layers.
3. `cogit commit-graph write --split=replace --changed-paths` builds one new **active** layer from reachable commits. This is not a cleanup command. The writer locks both publication names, syncs immutable content before switching the manifest, and leaves old files for readers. During conversion it preserves a content-addressed copy of the old graph and retires the single name last. If both layouts appear active after interruption, keep all files and inspect against a full backup; don't remove a live writer's lock. Queries can fall back; explicit verification and maintenance reject inconsistent state.

[The comparison](../scripts/lab_split_graph.py) seeds 40 commits, writes one layer, adds a commit, then alternates append and consolidation on fresh copies. It compares all 41 IDs with Git without graph acceleration and verifies each result with both readers. In six runs per mode on macOS, median release CLI time including startup was 22.66 ms for append vs 26.11 ms for consolidation. Append wrote a 1,246-byte layer plus an 82-byte manifest, leaving 5,034 active layer bytes. Consolidation wrote 3,854 bytes plus a 41-byte manifest. These are logical bytes, not disk blocks. Validation still reads all active layers and checks their objects before append. Memory holds the combined graph and positional map, O(V + E + filter bytes); appending avoids serializing old rows but not all O(V + E) traversal or object I/O. Path-filter construction adds tree comparisons. See [tests](../tests/graph.rs) for Git layers, clock skew, octopus merges and invalid data.

## Changed paths: never return a Bloom hit as a result

The exact test looks up a repository-relative literal file or directory in the current and first-parent trees, comparing `(mode, object ID)` or absence. A root compares against an empty tree. Directory IDs cover all descendants. This costs up to two tree reads per path component plus a parent commit read for each candidate, without loading blob payloads. An equal root tree ID ends the check early.

[Git's changed-path filters](https://git-scm.com/docs/git-commit-graph) summarize first-parent diffs. [cogit](../src/graph/bloom.rs) skips identical subtrees and records every changed entry, so `src/lib/a` also inserts `src/lib` and `src`. File/directory replacements explore both sides. Two MurmurHash3 seeds generate seven bit probes by double hashing, at ten bits per key rounded up to whole bytes. An empty diff gets one zero byte. A negative excludes **only this commit's comparison**, never its parents. A positive, missing filter or unindexed ID always takes the exact test. `log --path src` and `log -- src` visit all reachable commits, comparing each merge with its first parent like `show`; this is **not** Git's path-history simplification, rename following or a first-parent-only walk. Path selection is not combined with lane drawing.

## Validation and limits

* Queries fall back on missing, unreadable, unsupported or invalid graph data. Explicit `commit-graph verify` reports errors instead. The reader checks the repository hash, header, chunk bounds, fanout, sorted IDs, parent and filter ranges, and the level recurrence. A stale index is still valid for the immutable IDs it covers.
* A checksum alone cannot detect an incorrect filter with a newly computed trailer. A local build records just its 20- or 32-byte digest in `.cogit/commit-graph.checksum`, outside Git's graph files. In a chain it names the tip, whose `BASE` list binds all prior hashes. Every layer name and checksum is still verified. If absent or different (including a Git-written file), cogit checks **all** rows against objects and verifies filter coverage before permitting negatives. `verify` always does this. Losing the receipt costs work, not correctness. This is a cache for a trusted local repository, not authentication against someone deliberately forging both files. A graph query does not replace an object integrity scan.
* GC rechecks graph contents independently of a stale receipt. To repair a damaged cache, stop writers, back up the entire repository and work on a separate copy. For a single file, run `cogit commit-graph write` and then `cogit commit-graph verify`. For a split chain, run `cogit commit-graph write --split=replace` and then `cogit commit-graph verify --split`. Plain `--split` appends to the existing chain and can refuse a damaged layer. [Explicit repair](../src/graph/storage/rebuild.rs) preserves damaged bytes it replaces under `.cogit/commit-graph-damaged-<digest>`. Do not remove a live writer's locks.
* No corrected-date pruning or mmap. At most 256 layers and 128 MiB of active graph data. GC also validates the dependencies of retained, inactive layers under a separate budget. Unsupported timestamps fail the write rather than wrapping. Trees use cogit's modes and depth bound. For more than 512 changed keys or any non-ASCII change the writer uses an all-positive byte; non-ASCII queries bypass negatives to avoid historical signed-byte differences between Bloom versions. The reader supports the usual v1/v2, seven-probe, ten-bit settings and declines unverified oversized key sets.

## Measure the tradeoff

```sh
cargo test --locked --test graph
cargo build --release --locked
python3 -B scripts/lab_split_graph.py target/release/cogit
cargo test --locked --release --test graph -- --ignored --nocapture
```

The [fixture](../tests/graph.rs) creates 400 linear commits. `noise` changes every time; `lib/file` changes every 40 commits. One warm-up precedes nine measured runs per variant. Log timings include CLI startup and output comparison; the in-process ancestry timings include loading the graph each time. Counts are measured separately. On macOS arm64, Rust 1.101.0 and Git 2.54.0:

| Query | No graph | Local graph | Median wall time, before → after |
| --- | ---: | ---: | ---: |
| `log --oneline -- lib/file` (10 matches) | 400 exact checks | 10 exact checks | 159.863 → 31.680 ms |
| Is commit 400 an ancestor of 399? | 399 visited | 1 visited | 20.666 → 0.147 ms |

One build took 63.722 ms and produced a 25,956-byte graph plus the receipt. This negative ancestry query deliberately favors pruning. The path query still reads 400 commits. A common path, a false positive or a cold foreign graph can cost more than full traversal. See `target/internals/graph-measure.log` for the local run.

For graph size **G**, loading reads and retains O(G) bytes, including decoded rows and edges. Ordered maps add O(log V) per ID lookup. Building or checking visits O(V + E) vertices and links plus compared tree entries (ordered maps cost O(k log k) per k-entry directory), holds temporary directory maps and filter keys, and writes O(G) bytes when building. A query visiting W commits and F links needs O(W + F) traversal space and expected O(W log V + F) work after loading, excluding object I/O. Filters add hashing proportional to path length per probe set; exact comparisons scan decoded directories. A foreign-file coverage check can itself approach rebuild cost. The tests compare both graph directions with Git, all pairs in a merge DAG with exhaustive ancestry, and indexed log with an unindexed walk, including a real false positive, deletions, modes, corruption and stale tips.
