# Who introduced this line?

A log of changes to `chapter` can tell you when that name appeared. It cannot tell you that line 3 was line 2 of a file called `story` two commits ago. Walking back one commit per line repeats the same object reads and diff thousands of times. Instead, carry a group of final line numbers backwards through each comparison. This is attribution of saved bytes, not ownership or a judgment about an author.

## Predict the answer

In a fresh, disposable directory with an identity, create two changes and a pure move. Leave a different version on disk. Which of the three commits will be missing from the result?

```sh
cogit init
printf 'apple\npear\n' >story
cogit track story
first=$(cogit save fruit)
cogit mv story chapter
move=$(cogit save move)
printf 'apple\nplum\npear\n' >chapter
last=$(cogit save insert)
printf 'not saved\n' >chapter
cogit blame chapter >lines
printf '%s\tstory\t1\t1\tapple\n%s\tchapter\t2\t2\tplum\n%s\tstory\t2\t3\tpear\n' \
    "$first" "$last" "$first" >expected
cmp expected lines
test "$(cogit blame "$move" -- chapter | cut -f1 | sort -u)" = "$first"
headers() { awk 'length($1)==40 && $1 ~ /^[0-9a-f]+$/ {print $1, $2, $3} /^filename / {print}'; }
cogit blame --line-porcelain HEAD -- chapter | headers >actual
git --git-dir=.cogit --work-tree=. blame --line-porcelain HEAD -- chapter | headers >oracle
cmp oracle actual
```

The move introduced no new text. The first and last lines came from `story`; the last one shifted down by one. Always give Git the revision for this comparison: unlike a bare `git blame`, cogit defaults to the **saved HEAD**, not unsaved edits.

## Trace a line, not a position

1. [Read parents and tree IDs](../src/cmd/blame.rs) from the requested commit. Visit children before parents using the [topological order](../src/graph.rs). Otherwise a short merge lane could finish a parent before a longer lane delivers its lines.
2. The pending list for a commit, path and blob holds pairs `(current line, final line)`. Look up the same name in each parent. If absent, [infer a move](../src/delta_diff/rename.rs) by comparing disappeared and added paths. Exact moves can use IDs alone. Ties are not evidence of a move; skipped inexact searches due to the pair limit return an error rather than a fabricated origin.
3. Prefer a parent with an identical blob, even if it is the second parent. Otherwise compare complete lines, including their terminators, using [bounded Myers](../src/delta_diff.rs). The gaps **between** replacements match. Map child positions through those gaps and pass each line to the first matching parent in commit order. A line no parent can explain belongs to the current commit. That includes text introduced while resolving a merge.
4. Render in final line order after all checks pass. Default tab-separated fields are full commit ID, quoted original name, one-based original line, one-based final line and saved content. Split only on the first four tabs. `--line-porcelain` prints a subset of Git's format: one header per line with group length 1, `filename` and a tab-prefixed content line. It adds an output newline to an unterminated last line; default output preserves it. It does not print Git's author metadata.

## Limits and cost

For V commits and E parents the graph pass takes expected O(V + E) map work and stores the graph. It reads every reachable commit even if attribution stops early. Ordinary lookups read trees along the path. A missing name may require both full tree listings and candidate blobs. Detecting moves does not track arbitrary copies or moved blocks. Compare the [rename rules](internals-diff.md) with Git's heuristics. With repeated lines, several shortest scripts can be correct; they need not credit the same occurrence.

Per changed file pair, after interning the line bytes, the edit script costs O(N(D + 1)) time and O(N) extra space for N total lines and edit distance D. Also account for scanning pending lines, retained names, loaded bytes and the buffered answer. No persistent blame cache is written. Limits include 100,000 parent edges, 200,000 lines per text, 16 million diff work units and 32 MiB of output. Tree walks, blob reads and rename scoring have separate cumulative budgets. Binary content (NUL or invalid UTF-8), missing required objects and exhausted budgets are errors, not partial attributions.

Run `cargo test --locked --test blame` for [Git comparisons](../tests/blame.rs) across edits, renames, two-parent histories, repeated lines, unterminated input and failures. Compare the merge result with `git blame --line-porcelain HEAD -- PATH`, not just first-parent log output.
