# Build a Git-compatible data structure

Start with the [walkthrough](README.md#follow-the-file) if you want to see the bytes before reading Rust. Then follow this sequence. The question is not “which command do I type?” but “what invariant makes this shortcut safe?” Native Git provides independent answers in tests. In the transfer lab it also runs the [local peer](../src/transport/peer.rs); the protocol client is Rust.

The [lab map](lab-map.md) pairs each [course](course.md) chapter with an experiment and its Rust implementation. The numbers below group related **data structures**; use the course numbers for the learning order.

## Source tours and experiments

1. [Stat hints and cached trees](internals-index.md) → [v4 path compression](internals-index.md#how-does-index-v4-compress-paths) → [split index](internals-split.md) → [sparse checkout](internals-sparse.md)
2. [Myers, Patience and rename detection](internals-diff.md) → [blame](internals-blame.md)
3. [Best common ancestors, three-way merging and conflict stages](internals-merge.md)
4. [Reflogs, packed references and annotated tags](internals-refs.md) → [selectors and expiry](internals-expiry.md) → [reftable](internals-reftable.md)
5. [Pack entries, deltas and lookup](internals-pack.md) → [multi-pack index](internals-midx.md)
6. [Reachability and garbage collection](internals-gc.md)
7. [Topological order, commit graphs, generations and changed paths](internals-graph.md)
8. [Cherry-pick and linear rebase](internals-replay.md) → [interactive rebase](internals-interactive.md)
9. [SHA-1 and SHA-256 across all storage layers](internals-hash.md) → [convert a repository in either direction](internals-convert.md)
10. [Protocol and transfer with a trusted local bare peer](internals-transfer.md)

The labs describe this **source checkout**. Use the matching version of the CLI. Build from the root with `cargo build --release --locked`. For snippets that start inside a repository, use a fresh empty worktree with an isolated HOME, `target/release` on PATH, a fixed author and committer, and run `cogit init` first. Use one repository per chapter, not one for the whole series. [The integration walkthrough](../tests/internals.rs) combines the formats in disposable fixtures.

## Starting point and experiments

At `69ab6f9a02a07d0f338637a06dd2157dd8dd89f1` the single-path writer already reused verified HEAD subtrees **within one operation**. It discarded persisted `TREE`, wrote zero stat fields and only understood a flat stage-zero index. It used a diff library, merged whole paths, walked parents in memory, read loose refs and objects and had its own persistent operation cursor. These are the controls, not the features under study. Read [the save experiment](save-cost.md) first.

| Step | Build and inspect | Compare with Git | Failure and cost to measure |
| --- | --- | --- | --- |
| 1 | Index v2–v4 names, stat hints, racy timestamps, cache-tree counts and IDs | `ls-files --debug`, `write-tree` | Same length and mtime must not hide a change; count checked bytes and tree writes |
| 1b | `link`, shared index, delete/replace bitmaps, sparse checkout and `sdir` entries | `update-index --split-index`, `ls-files -t --sparse` | Missing base, late edits, skipped paths; overlay bytes vs full index |
| 2 | Shortest edit paths, unique-line anchors, inferred moves | `diff --no-index`, `diff -M` | Repeated lines and ties; edit length, candidate count, memory |
| 2b | Line origins across moves and merges | `blame --line-porcelain HEAD -- PATH` | Repeated lines, missing objects and binary files; diff budget |
| 3 | Best common ancestors, [virtual bases](internals-merge.md#two-best-bases), file moves, merged line ranges, conflict stages | `merge-base --all`, `ls-files -u`, `write-tree` | Ambiguity, abort and resume; graph visits and line work |
| 4 | Ref movements, numeric selectors, expiry, packed names, tags and reftable | `reflog`, `show-ref -d`, `cat-file` | Shadowed names, locks, undo; bytes and lookups |
| 5 | Non-thin packs, offset/reference deltas, sorted indexes and MIDX | `index-pack`, `verify-pack`, `cat-file` | Invalid bounds and chains; storage vs lookup cost |
| 6 | Mark, repack and reclaim only proven garbage | `fsck`, `count-objects` | Git cannot see cogit-only roots; count retained and reclaimed bytes |
| 7 | Topological order, generations, Bloom filters and [incremental graph layers](internals-graph.md#append-a-layer) | `commit-graph verify`, `rev-list` | False positives vs missed history; compare with exhaustive traversal |
| 8 | Replay a patch, then reorder, combine and split a private series | `cherry-pick`, `rebase`, `cat-file` | Conflicts and interruption, old and new IDs, work per commit |
| 9 | Repository hash, ID widths, embedded indexes and recovery | `rev-parse --show-object-format`, `fsck --strict` | Mixed formats, damaged checksums, bytes per ID |
| 10 | Advertise branches, transfer a pack and update a ref | `ls-remote --symref`, `fsck` | Lost push confirmation; compare peer tip, tracking ref and checkout |

Keep the parent, dates, identity and message fixed for byte comparisons. Compare legal order constraints rather than requiring identical tie breaking. For each example inspect both the happy path and the refusal path, including working bytes, modes, refs and index. Never try reclamation or history replacement in your source checkout. Derived data must be validated or ignored; unreadable authoritative data must stop a write.

## Reference run

On macOS arm64, Git 2.54.0 and Rust 1.101.0, the starting suite passed 112 tests. Build `69ab6f9` in a separate clean checkout with `cargo build --release --locked`. Copy its `target/release/cogit` to `target/internals/baseline` in an **empty** output directory in the current checkout. This historical timing control is not the [0.15.0 upgrade fixture](readiness.md#reproduce-the-local-checks). Run both examples below from the current source root:

```sh
python3 -B scripts/save_cost/run.py --case 100:1:normal:4 --case 1000:1:normal:6 --out target/internals/baseline.jsonl target/internals/baseline
```

Warm medians (discard only iteration zero): 100 files, 57.32 ms elapsed / 9.93 ms CPU / 4.00 MB peak RSS; 1,000 files, 82.98 ms / 36.02 ms / 4.82 MB. These small samples describe this machine, not a performance guarantee. Keep uninstrumented elapsed time separate from algorithm counters and logical payload bytes. Raw local evidence: `target/internals/{start.log,baseline.log,baseline.jsonl}`.

### Does a whole save get faster?

**No.** A faster query or smaller index does not imply a faster durable save. The integrated release run with the same arguments (`end-save.jsonl`) took 82.83 / 96.72 ms for 100 / 1,000 paths. All ten trials matched the original expected commit and tree IDs, object counts and worktree manifests. A separate interleaved experiment reduces sensitivity to host drift:

```sh
cargo build --release --locked
python3 -B scripts/lab_save.py target/internals/baseline target/release/cogit
```

[The experiment](../scripts/lab_save.py) rotates four binaries or modes per iteration: baseline, checkout, instrumented checkout, and an experimental concurrent append in that same disposable instrumented build. It checks the last entry in both reflogs on the newer builds, in addition to the original save contract. It prints JSONL to standard output; redirect it to a new file to keep the rows. Both measured policies still write and sync both logs. Eight warm medians after a complete warm-up, ms:

| Paths | Baseline | Checkout | Serial log pair alone | Concurrent pair alone |
| ---: | ---: | ---: | ---: | ---: |
| 100 | 54.41 | 62.94 | 8.80 | 8.92 |
| 1,000 | 85.81 | 97.70 | 9.07 | 9.74 |

The [two synchronous appends](../src/refs/reflog.rs) account for a cost similar to the gap, not proof that no other factor contributes. Running them concurrently did not improve the pair median and complicates failure ordering. Keep the simpler serial writer. Raw rows: `target/internals/save-policy.jsonl`. For the complete executable tour, see [testing](testing.md#test-an-implementation-lab).
