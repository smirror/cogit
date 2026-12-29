# From two snapshots to a reviewable diff

[Internals](internals.md) · [CLI comparisons](status-diff.md) · [Edits](../src/delta_diff.rs) · [Moves](../src/delta_diff/rename.rs) · [Rendering](../src/cmd/daily.rs)

A snapshot says which blob lives at each path. It does **not** say which lines were inserted or whether a file moved. Comparing line 10 to line 10 makes a one-line insertion look like a rewrite of everything that follows. Pairing the first deletion with the first addition can invent a move. We need two separate decisions: which paths to compare, then which lines to align. Neither decision changes stored history.

## Try both decisions

Run from the source root in Bash. This uses a private home and worktree, not the source repository as a fixture.

```sh
cargo build --locked --release -j 2
(
  set -eu
  bin="$PWD/target/release/cogit"
  lab=$(mktemp -d)
  trap 'rm -rf -- "$lab"' EXIT
  trap 'exit 1' HUP INT TERM
  export HOME="$lab" GIT_CONFIG_NOSYSTEM=1
  export GIT_AUTHOR_NAME=Reader GIT_COMMITTER_NAME=Reader
  export GIT_AUTHOR_EMAIL=reader@example.org GIT_COMMITTER_EMAIL=reader@example.org
  mkdir "$lab/work"; cd "$lab/work"
  "$bin" init
  printf 'x\na\na\n' >repeat
  printf '1\n2\n3\n4\n' >old
  "$bin" track -A
  "$bin" save base
  printf 'a\na\nx\n' >repeat
  "$bin" diff --algorithm myers
  "$bin" diff --algorithm patience
  mv old moved
  printf '1\n2\n3\n5\n' >moved
  "$bin" add -A
  "$bin" diff --cached --name-status
  "$bin" diff --cached -M --name-status
  git --no-optional-locks --git-dir=.cogit --work-tree=. diff --cached -M --name-status
)
```

Myers deletes and reinserts `x` (two edits); Patience aligns the unique `x` and moves the two `a` lines (four edits). Both reconstruct the new bytes. The final two commands should agree on `R075 old moved` and `M repeat` (tab separators). Without `-M` expect `A moved` and `D old` instead. The move has no effect on the comparison of `repeat`.

`--diff-algorithm` aliases `--algorithm`; `-M`, `--find-renames` and `--renames` opt in to move detection. The default remains Myers with separate additions and deletions. Worktree comparisons include tracked paths only; track the destination of a manual move. With existing picks, plain `diff` compares the index to disk; `--cached` compares HEAD to the index. A revision instead selects the left tree for a working-file comparison. `show` uses the same hunk renderer with default settings and stored blobs on both sides.

## Find the line edits

The straightforward dynamic program computes an insert/delete distance for every pair of prefixes. For lengths `n` and `m`, retaining the full grid for traceback takes O(nm) time and space. A rolling row gives just the distance in O(m) space: useful as a test oracle, not an edit script.

[Myers](https://doi.org/10.1007/BF01840446) views `(x,y)` as the number of items consumed on each side. Deleting or inserting costs one, matching equal items diagonally costs zero. On diagonal `k = x - y`, keep only the furthest `x` reached with `d` edits, then follow equal lines as far as possible. Run this search from both ends. The reverse diagonal paired with `k` is `n - m - k`. At the first overlap the two costs sum to the shortest distance `D`: `d + d - 1` after a forward step or `d + d` after a reverse step. Split there, discard the frontiers and solve both smaller problems. Equal prefixes and suffixes need no search. An explicit stack avoids input-dependent call depth.

For `N = n + m`, this takes O(N(D+1)) item comparisons and O(N) auxiliary space, not a saved frontier per edit depth. Very different files can still cost quadratic time. Byte comparisons and hashing long lines have their own cost. [Git's xdiff](https://github.com/git/git/blob/master/xdiff/xdiffi.c) also uses bidirectional search but can trade optimality for speed and adjust hunk boundaries. Compare cost against [Git `--minimal`](https://git-scm.com/docs/git-diff), not an assumption that every shortest alignment prints the same patch.

[Git Patience](https://github.com/git/git/blob/master/xdiff/xpatience.c) favors distinctive common lines. In cogit, count occurrences **in this gap**. Visit the items unique on both sides in left order; find a longest increasing subsequence of their right positions. Binary search chooses a pile and predecessor links recover a noncrossing chain. Repeat between anchors. No anchors means Myers for that entire gap. A pass over `s` items and `u` unique pairs costs expected O(s + u log(u+1)) item operations and O(s) space. Repeated passes can rescan unbalanced gaps; this is not a global O(N log N) guarantee.

### Contract for a merge caller

`cogit::delta_diff::edits(&old, &new, Algorithm::Myers)` accepts slices of `Eq + Hash` items. For text use `let old = lines(base); let new = lines(side);` with byte slices. The returned `Vec<Edit>` contains ordered, coalesced, zero-based half-open ranges, **only** changes. Copy the unchanged gap, replace `old[e.old]` with `new[e.new]`, then copy the untouched tail. An empty `old` is an insertion at that boundary, an empty `new` a deletion. For `first\nsecond\n` → `first\nnext\nsecond\n` the only edit is `old: 1..1, new: 1..2`. Compute both sides relative to the same base to compare their `old` ranges. The API does not choose a conflict policy or require a repository.

The CLI keeps line terminators in the comparison. Three context lines on each side mean six unchanged lines join two edits into one hunk, seven separate them. A nonempty range starts at one-based line `start+1`; a zero-length range prints the preceding line number and `,0`. Counts of one are omitted. The renderer writes `\ No newline at end of file` immediately after **each** unterminated line it emits, even a context line. CRLF is preserved. NUL or invalid UTF-8 anywhere produces a binary notice, not lossy text. Equal bytes need no hunks even when mode or path changes. This is review output, not a complete Git patch: no blob-ID line, function heading, attributes, text conversion or binary patch.

## Infer a move without inventing history

A naive search would repeatedly read all `r × a` removed/added pairs. [Git diffcore](https://git-scm.com/docs/gitdiffcore) first looks for exact matches and uses [content estimates](https://github.com/git/git/blob/master/diffcore-delta.c) and [pair selection](https://github.com/git/git/blob/master/diffcore-rename.c) for harder cases. Our smaller policy is deliberately conservative:

1. Group only disappeared and newly appearing paths by blob ID. One source and one destination with the same ID give 100%, including binary and empty files. Reserve ambiguous exact groups without pairing them. A surviving source is not a rename candidate.
2. For the remaining nonempty text files count bytes per distinct full line, including its ending. Sum the smaller byte counts for shared lines, divide by the larger file size and round **down** to a whole percent. Repeated lines cannot be reused. Reordering can share every line, so cap inexact scores at 99. Require at least 50% and a unique best score **in both directions**. Ties stay `D`/`A`; do not rematch weaker alternatives. No copy detection, directory detection or Git basename tie-break. Git can score long lines, binary data and ambiguous candidates differently.
3. Exact grouping uses ordered maps. If more than 10,000 inexact pairs remain, skip similarity entirely and keep the exact results. Otherwise load each candidate at most once for scoring. Keep the destination histograms and one source histogram, not a pair matrix. Expected work after hashing is at most `a` scans per source histogram; one very large file can still consume substantial memory. Patch rendering reads the selected contents separately. A worktree reread must still match the scanned entry; a read failure aborts before any buffered output is printed.

## Measure and verify

```sh
CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=2 cargo test --locked --test delta_diff
cargo build --release --locked -j 2
python3 -B scripts/lab_diff.py target/release/cogit
```

[Tests](../tests/delta_diff.rs) replay both algorithms on all 65,025 ordered pairs of two-symbol sequences of lengths 0–7 and compare Myers with an independent rolling-row optimum. Other cases compare `git diff --no-index --minimal --numstat`, actual patches excluding Git's `index` lines, and cached `-M` results. They also exercise repeated lines, equal scores, the candidate cap, mode changes, embedded NUL, invalid UTF-8, no final LF, invalid arguments and an unreadable blob.

[The lab](../scripts/lab_diff.py) alternates each pair of commands, discards one warm-up per command, then takes five per-process medians. Release CLI on macOS arm64, Rust 1.101.0, Git oracle 2.54.0. Times include process startup, repository reads and rendering; RSS is whole-process peak from `wait4`, not the size of one data structure.

| Fixture | Elapsed ms | Peak RSS bytes | Stdout bytes |
| --- | ---: | ---: | ---: |
| 20,000 lines, Myers | 5.60 | 5,603,328 | 2,425 |
| Same, Patience | 7.86 | 9,191,424 | 2,425 |
| 32 cached moves, names only | 4.86 | 3,801,088 | 512 |
| Same, names with `-M` | 6.38 | 4,046,848 | 544 |

The line case compares two 220,000-byte inputs with 20 replacements (`D=40`); the working file is also scanned before rendering. For moves, 16 exact IDs reduce 1,024 possible pairs to 256. The remaining 16 sources and 16 targets each supply 1,100 bytes: 35,200 logical bytes for similarity, versus zero similarity reads without `-M`. These are payload counts, **not** physical disk traffic or total repository I/O. The OS reported zero block operations in these warm samples. Raw local observations: `target/internals/diff-measure-final.jsonl`. Rerun on your own workload before drawing a performance conclusion.
