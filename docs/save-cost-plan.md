# Save cost: decision record before the comparison

Base and pre-implementation main: `0ca04c60cd07402edd05b2f0c91096dcfaf66385`.
The only pre-existing untracked path was `.pi/`. The [maintenance policy](roadmap.md)
puts data safety and Git compatibility first. The last local verification record
(`target/v020/followup/main-checks.log`) covers missing indexes and shelf conflicts;
it is not a performance baseline.

## What counts as a save

In a disposable repository, register `a` and `b`, save them, pick `a`, edit it again
and edit `b`. The current CLI **rejects** `save selected b` while that pick exists.
`commit only-pick` records the index (`a` at pick time and old `b`). Now `save
selected b` changes only `b` and `save all` picks up the later `a`. None rewrite
the files. `save` without paths also respects existing picks. See `tests/daily.rs`,
`tests/pick_save.rs`, `tests/tracking.rs` and the four before/after records in
`target/save-cost/semantics.jsonl`. Never turn a pick conflict into a silent save.

The base acquires a nonblocking directory flock and `index.lock` before reading
HEAD and the index. `snapshot::from_tip` inflates the full tree and checks each
blob. `stage::prepare_save` scans both maps per prefix and clones both snapshots.
`write_tree` checks blobs again, constructs all directories and attempts to store
them, even on a cache hit. `Workspace::apply` rechecks refs/index, journals the
operation and publishes the index, ref and cursor before releasing the lock.

## Pilot and decision rules

Raw pilot: `target/save-cost/pilot{1,2}.jsonl`, stock release and instrumented
copy alternated. 1k/10k/100k distinct small blobs, 100 files per directory, edit
one. First trial separated, not called a cold-cache test. Warm stock medians were
108.7/590.4/6746.9 ms (3/4/4 runs); range divided by median 3.8/6.8/5.7%.
Probe median differences −1.1/−0.1/−2.2% are within this spread, not speedups.
The last 100k probe read 200,000 blobs (99,999 repeats), tried 1,001 trees and
published two. HEAD traversal and rebuilding each took about 3.2 s; selection
and copying took about 35 ms, publication about 240 ms. Optimize in that order.

- Primary: `save measure d00000/f000000`, 100k distinct files. Compare plain
  release wall time from spawn through exit and, separately, probe lock hold.
  Target at least 15% median reduction in each (over twice pilot spread), no
  more than 10% p95 slowdown. For unchanged paths keep verified reads; require
  fewer repeated blob reads and generation only on changed ancestor chains.
  Do not count a reduction of work as a speedup unless wall time passes too.
- For each of 1k, 10k, 100k, run two fresh paired fixtures in opposite binary
  orders. Report first position separately; use 10 further paired iterations per
  fixture (20 warm per binary, alternating order). Use the same inputs and
  fixed metadata for probes, at least five warm probe runs per scale. Use
  sample median and nearest-rank p95. No outlier trimming or cache flushing.
- Controls: 10k wide, deep, shared IDs, unrelated 32 MiB blob, 10 changes,
  and no changes; 1k all changed. One first plus at least five warm samples
  per implementation, including probe coverage. Small-sample p95 is only
  descriptive. Investigate >10% median wall regressions (or >10 ms for short
  runs, whichever is larger), and >20% CPU or peak RSS increases. Confirm a
  flagged result on a fresh reversed run before deciding. Prefer the serial
  version unless workers win by at least 15% for that workload without such
  regressions. Measure preparation, parallelism and lock changes independently.
- For alternatives screen on small cases first (first + three warm), then on
  100k if necessary. If a threshold is missed, investigate the dominant phase,
  test a safe alternative and rerun the affected comparison. Stop when targets
  and controls pass, or when the remaining measured bottleneck is required by
  the format/safety contract and tested alternatives cannot reduce it. Discard
  incorrect implementations regardless of performance. Stop unsafe runs on
  insufficient space, preserve diagnostics and do not extrapolate missing data.
- Include HEAD-to-response, CPU, peak resident memory, logical payload bytes
  read/written, blob counts and unique IDs, tree attempts and new objects.
  Measure normal CLI time and CPU/RSS without probes. On this macOS host
  `wait4` block counters are zero; do not claim physical disk bytes. Compare
  process contention separately: attempts, successful commits, refusals,
  retries, acquisition latency, hold duration and failed preparation objects.
  This is a nonblocking lock, not a waiting queue.
