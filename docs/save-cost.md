# Saving one path in a large repository

With 100,000 distinct files, `cogit save measure d00000/f000000` no longer
inflated the 99,999 unrelated **old blobs a second time**. It still verified
every distinct HEAD blob, including the previous version of the selected file.
The median release CLI time fell from **4.976 s to 1.720 s** (2.89×); p95
fell from **5.357 s to 1.973 s**. This is not a constant-time save.

## Medium repositories: the 0.3.0 comparison

A one-path save still has to validate **every distinct blob** in the old tree. Instead of skipping an unselected object or overlapping the two durable reflog appends, [the verifier](../src/snapshot.rs) starts using its two readers at 512 distinct IDs instead of 65,536. It joins them before publishing anything. A single available CPU, a short list or many paths with few unique IDs still use the serial loop. This is a scheduling choice, not a change in asymptotic cost: O(distinct object bytes) input, O(distinct IDs) bookkeeping and up to two live decode buffers instead of one. Large objects can cost substantially more memory than the tiny blobs measured here. 512 is a policy between two measurements, not a fitted crossover.

Compare release builds of `74ce549` and the same code with **only** this cutoff changed. Run `python3 -B scripts/save_cost/paired.py /path/to/before /path/to/after --pairs 24` (also try `--shape shared`). The [driver](../scripts/save_cost/paired.py) alternates AB/BA after two discarded warmups, resets both reflogs, checks their old and new tips, and compares the commit, tree, staged entries and all worktree bytes and modes with Git outside the timed interval. Time includes process startup. This is a warm macOS sample, not a prediction for other storage.

| Distinct blobs | Wall median ± median absolute deviation, ms | CPU median, ms | Peak RSS median, MiB |
| ---: | ---: | ---: | ---: |
| 100 | 72.57 ± 16.69 → 75.57 ± 18.17 | 11.91 → 11.74 | 4.72 → 4.69 |
| 1,000 | 94.67 ± 3.84 → 86.67 ± 4.00 | 38.37 → 47.15 | 5.52 → 5.59 |

At 1,000, 22 of 24 pairs improved. A separate 12-pair run gave 87.85 → 80.77 ms (9 wins). The ~8% wall reduction **costs more CPU**. Both 100-path cases run identical serial code; the small increase in separate medians is within the observed scatter. With 1,000 paths but only 100 IDs both use that same serial path (65.81 → 63.67 ms); no speedup is claimed there. `wait4` reported zero block transfers on this host, not zero I/O. A separate [instrumented build](../scripts/save_cost/build_probe.py) counted 1,001 blob reads including the new one, 53,978 compressed loose bytes read, 2,906 written, 562,793 index bytes read and 80,356 written at 1,000. Probes are not timing inputs. See [the failure tests](../tests/incremental.rs) for corruption in either half of the verification list. The larger historical comparison below predates this change.

### Recheck with the 0.12.0 feature set

Using the same driver with `--pairs 16`, the original `74ce549cdf2260455659f98847a2d783e58a81bf` release build and the 0.12.0 candidate on macOS, the default SHA-1 files layout gave these warm results. This compares **whole binaries**, not just the cutoff.

| Distinct blobs | Wall median ± MAD, ms | CPU median, ms | Faster pairs |
| ---: | ---: | ---: | ---: |
| 100 | 51.80 ± 1.54 → 51.19 ± 1.46 | 10.78 → 11.37 | 9/16 |
| 1,000 | 77.82 ± 2.73 → 66.80 ± 1.54 | 37.66 → 40.63 | 16/16 |

At 1,000 paths wall time fell about 14% while CPU time rose about 8%. The small case remains within the run-to-run variation. Compare within each run, not across runs: storage and scheduling conditions differ. The driver prints per-trial JSON with binary digests, order and result IDs; retain stdout to repeat the analysis.

## Why two trees, not one thousand and one?

Imagine a root with 1,000 folders of 100 files each. A Git tree contains child
names, modes and IDs. Editing one file changes its folder's ID and hence the
root ID, but none of the other 999 folder IDs. The old writer rebuilt all
1,001 trees and discovered that 999 already existed. Both versions stored
**two** new trees. The new writer only *attempted* two.

1. [Expand and verify HEAD](../src/snapshot.rs). Keep directory IDs and the
   set of verified blob IDs only for this operation. Still visit every tree;
   deduplicate blob checks by ID. Missing or corrupt unrelated data is fatal.
2. [Resolve the selection](../src/stage.rs) by exact key and `directory/`
   range in the ordered maps. Consume the expanded HEAD map rather than clone
   it. Update a copy of the index; retain the original for rollback. Mark
   changed paths' ancestors, stopping at an already marked prefix.
3. For a dirty directory, enumerate immediate children in Git order. For a
   clean directory, reuse its checked ID and seek past all its descendants.
   Disappearing last children need no empty tree. Previously stored empty
   subtrees use the old writer to preserve its pruning behavior. Explicit
   picks still take precedence; mixing them with a path save remains an error.
4. For explicitly named indexed files, release the initial locks during object
   preparation. [Reacquire](../src/workspace.rs) and compare the symbolic HEAD
   chain and value, logical index and selected file bytes/modes or absence.
   Lock and recheck refs and index before publication. A mismatch rejects the
   attempt without retrying it. The same checkout journal, cursor and recovery
   rules apply. Never prune objects just because they are unreferenced.

**Remaining cost.** For N indexed paths, HEAD expansion and map validation still
visit the whole dataset (ordered-map construction/lookups can take O(N log N)
for bounded path lengths). Distinct blob verification costs at least the bytes
read and inflated. Selection uses ordered seeks plus matches and deduplication;
rebuilding depends on the sum of the widths of dirty ancestors, not just the
number of edits. A wide root can still require listing N entries. Index cloning,
comparison, v2/v3 serialization, the old/new snapshots in the operation record
and recovery journal remain whole-index work, with O(N) entries in memory.
The selected working file is read **twice** on the optimistic path. A new
process does not inherit verification results.

## Measurements

Base and pre-change main `0ca04c60cd07402edd05b2f0c91096dcfaf66385`; candidate
is the source at `b19f4eb` (SHA-256 of `git diff 0ca04c6 b19f4eb -- src`:
`99b809d4ed1e018145d41002aa974446e8b3c32dcd8c6b3794c3257ee0bbc91f`).
Apple M4 Pro, 14 CPUs, 64 GiB, macOS 27.3.1 arm64, APFS on a USB SSD,
Rust 1.101.0 release, Git 2.54.0, Python 3.15.3. See the [pre-measurement
plan](save-cost-plan.md) and [reproduction protocol](../scripts/save_cost/README.md).

All pairs below are **base → candidate**. Normal CLI wall and CPU times in ms,
peak RSS in MiB, medians except for nearest-rank p95. Each size uses 20 warm
measurements per executable across two fixtures in opposite order.

| Files | Wall p50 | Wall p95 | CPU | Peak RSS |
| ---: | ---: | ---: | ---: | ---: |
| 1,000 | 102.4 → 80.5 | 143.8 → 89.2 | 54.5 → 32.6 | 4.7 → 4.6 |
| 10,000 | 596.5 → 351.8 | 610.4 → 361.8 | 536.1 → 290.4 | 14.6 → 11.6 |
| 100,000 | 4976.0 → 1720.4 | 5357.1 → 1973.2 | 4835.2 → 2858.7 | 133.9 → 107.1 |

First 100k samples (not a cache flush): base first 18204 ms then candidate
1840 ms; candidate first 6775 ms then base 11816 ms. Separate diagnostics
(10 warm runs) measured HEAD-read start through output at 5067 → 1680 ms.
All 22 plain 100k attempts per version (including the first samples) succeeded
without refusals or retries. Both versions and the Git oracle produced tree
`9571b6e1f5a9c1757b4f6702afeefa7e15a0c2c3` and commit
`7635bfc01f37155e534a3cc30fa396a0be45639b` with identical stage entries.

These are complete reruns in `target/save-cost/recheck/`, after extending the
context guard and replacing the selected-file check with full worktree checks.
The earlier 6483 → 2232 ms run is not pooled with them. Outside timing, all
430 trials (including controls and overhead checks) matched independent Git
checkouts for every file's path, content and executable bits. All 82 trials at
100k had the same manifest, SHA-256
`7c8d407b4b0fcba81a386a683c02ba63c5b58462ceaaa0851c336deae667a62d`.
Scanning the entire worktree between trials can affect subsequent cache state;
compare versions within the same protocol.

To separate mandatory validation from reconstruction, the 100k probes timed
these phases independently. Medians do not necessarily add up to the median
total. In particular, the old writer's second verification pass falls in the
**tree** phase, not the initial HEAD check.

| Phase (ms) | Base | Candidate |
| --- | ---: | ---: |
| Resolve HEAD, read index, expand trees and verify blobs | 2453.60 | 1358.15 |
| Decide pick/selection, copy maps and process selected files | 37.78 | 38.21 |
| Validate result and build trees, including blob rechecks | 2301.68 | 24.35 |
| Make commit and (candidate) reacquire and recheck | 9.04 | 33.20 |
| Publish through response | 235.91 | 233.58 |

The 100k probes recorded:

| Counter or interval | Base | Candidate |
| --- | ---: | ---: |
| Blob reads / repeated reads | 200,000 / 99,999 | 100,001 / 0 |
| Tree attempts / new trees | 1,001 / 2 | 2 / 2 |
| New blobs / commits | 1 / 1 | 1 / 1 |
| Logical read / write MiB | 33.20 / 38.17 | 35.78 / 38.17 |
| Successful lock acquisitions per save | 1 | 2 |
| Median summed acquisition latency (µs) | 2.50 | 5.33 |
| Median summed lock hold (ms) | 5063.60 | 284.36 |
| Lock hold p95 (ms; maximum of 10) | 5735.24 | 297.23 |

Total measured logical **reads increased**: another whole index read on
reacquisition outweighed the compressed small blobs saved. Writes still include
the full index and two large records. These are payload counts, not physical I/O.
Probes ran separately, so their lock time must not be subtracted from a normal
CLI median. In an interleaved probe check, 100k medians were 4825 vs 4867 ms
(base plain vs metered) and 1658 vs 1674 ms (candidate). The SSD's write
latency varied substantially, particularly in the 1k and contention trials.

### Controls

Five warm samples after a separate first sample; these p95s are just maxima.
10,000 paths unless noted. The large blob is 32 MiB of repeated bytes, so the
savings are mainly inflation and verification, not device traffic.

| Case | Wall p50 ms | p95 ms | Blob reads | Tree attempts |
| --- | ---: | ---: | ---: | ---: |
| Wide root | 599 → 351 | 642 → 366 | 20,000 → 10,001 | 1 → 1 |
| Deep paths | 944 → 630 | 980 → 656 | 20,000 → 10,001 | 1,901 → 20 |
| 100 distinct blob IDs | 516 → 98 | 560 → 101 | 20,000 → 101 | 101 → 2 |
| Unselected large blob | 721 → 421 | 769 → 445 | 20,000 → 10,001 | 101 → 2 |
| 10 changes | 706 → 463 | 940 → 572 | 20,000 → 10,010 | 101 → 11 |
| No change (refused) | 301 → 278 | 310 → 314 | 10,000 → 10,000 | 0 → 0 |
| All 1,000 changed | 7387 → 7501 | 7608 → 9224 | 2,000 → 2,000 | 11 → 11 |

No control crossed the predeclared median regression limits. When everything
changed, the median **increased 1.5%** and the maximum of five rose 21%.
There is no whole-save speedup here: all objects must be generated.

### Worker and locking decisions

Before changing locks or adding workers, incremental generation alone reduced
1k plain wall time from 109 to 86 ms and 10k instrumented time from 916 to
415 ms (three warm samples each). At 10k it eliminated 9,999 repeated blob
reads and 99 tree attempts. The full comparison above does **not** attribute
all of its gain to tree reuse or to selection, which was already inexpensive.

At 100k, sequential/two/four verification workers took 3647/2386/1736 ms
with 3476/4115/5435 ms CPU in the screening run. Four spent 56% more CPU
than serial. Two were retained only for large sets of distinct objects:
65,536 is a conservative cutoff between the 10k and 100k tests, not a measured
crossover. At 10k, two used 27% more CPU than serial on the reverse run; at
1k the reverse wall win was only 6%. Workers are bounded by available CPUs.
A separate file-read/compress/store kernel took 33 vs 58 ms for one 4 KiB
blob with direct execution vs dispatch. Dispatch won for larger batches, but
that kernel did not measure an end-to-end save or validate publication. Blob
creation stays serial. Only immutable verification runs in parallel.

Moving preparation out of the lock is a **trade-off**, not the source of all
the speedup. Compared to the same incremental algorithm held under one lock,
the reverse 100k screen reduced hold from 2173 to 344 ms but increased wall
from 2178 to 2440 ms. The initial screen also showed a wall penalty. We keep
the split for the large reduction in exclusion and the measured net win over
stock. Directory, full, pick-based and non-indexed selections stay serialized.

In two rounds of six simultaneous pairs per version (10k files), each had
12 successes, 12 immediate refusals, zero internal retries and no new unreachable
objects. Median successful hold was 599 → 63 ms pooled in the final runs.
It was not consistently better in earlier trials (one round: 718 → 1241 ms).
Successful acquisition took 2.65 → 5.06 µs and refused attempts 3.08 → 2.67 µs. The flock is nonblocking;
there is no queued wait. We do not claim greater multi-writer throughput.

In deterministic races at the preparation boundary, a competing save, pick
or switch could finish on the candidate. Each stale outer attempt refused to
publish and left three unreachable loose objects (blob, tree, commit). While
publishing, both versions rejected the competitor. A writer must still serialize
index/ref/journal/cursor publication. The [recovery guide](recovery.md) applies
if interrupted. The [race harness](../scripts/save_cost/races.py) exercises
termination after journaling, index publication and ref publication, a real per-process
file-size limit, a missing index and late file/ref changes. The
[incremental save tests](../tests/incremental.rs) also check that a corrupt
unrelated object blocks a save. Not tested: physical power loss, actual disk exhaustion, hostile object
replacement during a single verification, other hardware or a cold disk cache.
