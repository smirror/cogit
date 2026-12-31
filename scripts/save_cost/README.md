# Reproduce the save measurements

Read the [decision rules](../../docs/save-cost-plan.md) and [results](../../docs/save-cost.md) first. Use a Unix host, Git, Python 3.11+ with assertions enabled, the pinned Rust toolchain and a fresh output directory. Run from the checkout root. Point `TMPDIR` at a private scratch directory on the device you want to measure, **not** an existing repository. Check space and I/O load before stepping up from 1k to 10k and 100k. The runner requires at least 4 GiB free before each timed fixture. The original run started with 32 GiB free. Do not run other benchmarks in parallel.

This is a **historical protocol**, not a current-checkout lab. For the original comparison use a separate checkout of `69ab6f9a02a07d0f338637a06dd2157dd8dd89f1` and its scripts. Prepare the locked dependencies for both revisions before the offline builds. In particular, `variant.py --workers` expects a numeric cutoff in `src/snapshot.rs`; newer sources use a named constant. For a smaller exercise on current sources, see the [reference run](../../docs/internals.md#reference-run).

## Build and check the inputs

```sh
set -eu
: "${TMPDIR:?set TMPDIR first}"
df -h "$TMPDIR"
s=scripts/save_cost
d=target/save-reproduction
base=0ca04c60cd07402edd05b2f0c91096dcfaf66385
mkdir -p target
mkdir "$d"
git rev-parse HEAD origin/main
git diff --exit-code HEAD -- Cargo.toml Cargo.lock rust-toolchain.toml src
cargo build --locked --release
cp target/release/cogit "$d/final"
python3 -B "$s/variant.py" --ref "$base" "$d/base"
python3 -B "$s/variant.py" --ref "$base" --probe "$d/base-meter"
python3 -B "$s/build_probe.py" "$d/final-meter"
for b in base final; do
  python3 -B "$s/run.py" --case semantics --out "$d/$b-semantics.jsonl" "$d/$b"
done
```

`variant.py --ref` takes `src`, both Cargo files and the toolchain pin from the specified revision. Without `--ref` it uses the working tree. The original comparison predates the 0.2.1 version bump, which changed the package version but not the save code. No checkout or installation is needed. The initial Cargo build populates the dependency cache for subsequent offline builds. `build_probe.py` injects hooks only into disposable source copies. It fails if a probe site is missing or ambiguous. Normal CLI measurements never use those hooks. Preserve the four binary hashes, `git diff` and system details with the data.

Each `--case` is `tracked:changed:shape:iterations`, including iteration 0. Binary order reverses every iteration. JSONL files are created exclusively: use new names for reruns. One case uses one temporary repository, separate HOME and real `.git` sentinel. The harness checks cleanup on normal exit. Do not use Python `-O`.

## Main comparison and controls

```sh
main_cases() {
  python3 -B "$s/run.py" --case 1000:1:normal:11 --case 10000:1:normal:11 \
    --case 100000:1:normal:11 "$@"
}
main_cases --out "$d/main-forward.jsonl" "$d/base" "$d/final"
main_cases --out "$d/main-reverse.jsonl" "$d/final" "$d/base"
main_cases --out "$d/main-probes.jsonl" "$d/base-meter" "$d/final-meter"
controls() {
  python3 -B "$s/run.py" "$@" "$d/base" "$d/final" "$d/base-meter" "$d/final-meter"
}
controls --case 10000:1:wide:6 --case 10000:1:deep:6 --case 10000:1:shared:6 \
  --case 10000:1:large:6 --case 10000:10:normal:6 --case 10000:0:normal:6 \
  --out "$d/controls.jsonl"
controls --case 1000:1000:normal:6 --out "$d/all.jsonl"
python3 -B "$s/run.py" --case 1000:1:normal:6 --case 10000:1:normal:6 \
  --case 100000:1:normal:4 --out "$d/meter-pairs.jsonl" \
  "$d/final" "$d/final-meter" "$d/base" "$d/base-meter"
python3 -B "$s/summarize.py" "$d"
```

The normal layout has 100 files per directory. Wide uses one root, deep adds 18 directory levels, shared repeats 100 distinct values and large appends 32 MiB to the last, unselected file. Changes are spread evenly. All changed means no path arguments. No change means explicitly naming the first unchanged file and expecting refusal.

Git seeds `.cogit` with a fixed parent (`base`), stage-zero index and loose objects. Author and committer are `Test <test@example.org>` at `@1700000000 +0000`; the message is `measure`. An independent bare object directory with a read-only alternate computes the expected tree, commit and `ls-files --stage -z` using native Git. Git materializes the oracle index with `checkout-index --all` in an independent directory. Outside the timed interval, the runner hashes every file's relative path, execute bits and SHA-256 content digest in deterministic order. It compares the initial fixture and **every** post-command manifest to this Git checkout, rejecting unexpected files, missing files, symlinks and changes to unselected files. Each record includes `native_worktree` and `observed_worktree`. Before resetting, the runner also checks IDs, every index entry, expected new objects, recovery state and the separate `.git` file modes and hashes. It removes only generated outputs in its own fixture. `tests/incremental.rs` also compares **all** worktree bytes and executable bits against a separate Git checkout across edits, deletion, creation, rename and path type changes.

`summary.json` contains first times separately and warm p50, nearest-rank p95, min and max. The console columns after the binary are wall, CPU, peak RSS, wall p95, hold, acquisition, blob reads, tree attempts, new trees, payload read and written (ms, MiB, µs for acquisition). An `investigate` line requires a reversed repeat; the main threshold assertions alone do not establish correctness. Inspect `meter-pairs.jsonl` separately for probe overhead. Raw `wall_ns` spans process creation through `wait4`; CPU and RSS are child resource usage. `probe` timestamps are monotonic offsets from CLI entry; `response` is at report drop. Hold and acquisition sum all successful workspace flock intervals per process. Read bytes count index, compressed loose objects and work files; writes count index, compressed new objects, journal and operation data. They exclude refs, filesystem metadata and kernel caching.

## Component and failure experiments

```sh
for w in 1 2 4; do
  python3 -B "$s/variant.py" --workers "$w" "$d/w$w"
done
python3 -B "$s/run.py" --case 1000:1:normal:5 --case 10000:1:normal:5 \
  --case 100000:1:normal:4 --case 1000:1:shared:5 --out "$d/workers.jsonl" \
  "$d/w2" "$d/w1" "$d/w4"
python3 -B "$s/run.py" --case 10000:1:normal:6 --case 1000:1:normal:6 \
  --case 1000:1:shared:6 --out "$d/workers-reverse.jsonl" "$d/w4" "$d/w1" "$d/w2"
python3 -B "$s/generation.py" "$d/generation2.jsonl"
python3 -B "$s/variant.py" --serialized --probe "$d/locked-meter"
python3 -B "$s/run.py" --case 10000:1:normal:5 --case 100000:1:normal:4 \
  --out "$d/lock-screen.jsonl" "$d/final-meter" "$d/locked-meter"
python3 -B "$s/run.py" --case 100000:1:normal:6 --out "$d/lock-reverse.jsonl" \
  "$d/locked-meter" "$d/final-meter"
python3 -B "$s/races.py" "$d/base-meter" "$d/final-meter" --out "$d/final-races.jsonl"
python3 -B "$s/context_race.py" "$d/final-meter" > "$d/context.jsonl"
python3 -B "$s/writers.py" "$d/base-meter" "$d/final-meter" --out "$d/writers.jsonl"
python3 -B "$s/writers.py" "$d/final-meter" "$d/base-meter" --out "$d/writers-reverse.jsonl"
```

Worker variants force the requested ceiling even on small inputs. `--serialized` retains the initial locks through preparation. Combine `--workers 1 --serialized` for an incremental-only control on current code. These are reproductions of the mechanisms, not byte-identical historical pilots. `generation.py` isolates blob generation outside the save path. `races.py` uses explicit process barriers, kills only its own child, and limits only its own child's file size. Forced pauses are **not** latency samples. `writers.py` launches two unpaused processes on separate paths, checks winners and losers, and counts newly unreachable objects with Git.

Final local evidence: **`target/save-cost/recheck/`** for all paired runs, controls, probes, context races, writer and failure tests, binary hashes, source diff, `verification.log`, `summary.json` and `ci.log`. The first study only hashed selected files and its context command could interleave with a writer. Its results are superseded, not pooled. `context_race.py` stops just before rendering status; both competing commands must now fail busy and succeed after rendering. The earlier behavior is recorded in `old-context.jsonl`.

Original local evidence and component screens: `target/save-cost/` (not shipped). `environment.txt`, `preregistered.txt`, `binaries.txt`, `final.patch`, `pilot{1,2}.jsonl`, `c1-{pilot,profile}.jsonl`, `workers*.jsonl`, `lock-*.jsonl`, `generation2.jsonl`, `semantics.jsonl`, `final-semantics.jsonl`, the main/control and race filenames above, `summary.json` and `ci.log`. The initial failed generation build is logged in `generation.log`; only the offline Cargo rerun is used. `target/` is disposable: copy evidence elsewhere before `cargo clean`.
