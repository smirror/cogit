# Which movements should a reflog retain?

Commits record parents. Reflogs record movements of **names**. A switch can log a movement between identical IDs, and undo can move a name to a commit that is not a parent. Counting parents or sorting timestamps cannot implement `HEAD@{1}`.

## Compare one log with Git

Use **only a newly initialized disposable directory** with an identity. The example expires records. Never test on your real repository. Keep the files backend for this exercise.

```sh
cogit init
export GIT_AUTHOR_DATE='@1100000000 +0000' GIT_COMMITTER_DATE='@1100000000 +0000'
printf first >file
cogit track file
first=$(cogit save one)
export GIT_AUTHOR_DATE='@1100000001 +0000' GIT_COMMITTER_DATE='@1100000001 +0000'
printf second >file
last=$(cogit save two)
g() { git --git-dir=.cogit --work-tree=. "$@"; }
test "$(cogit rev-parse 'main@{1}')" = "$first"
test "$(cogit rev-parse 'HEAD@{1}')" = "$(g rev-parse 'HEAD@{1}')"
cp .cogit/logs/HEAD original-head
cp .cogit/logs/refs/heads/main original-log
cogit reflog expire main --expire 1100000001 >preview
cmp original-log .cogit/logs/refs/heads/main
grep -F 'dry-run: 1 of 2 entries' preview
# The second record is exactly on the cutoff. Keep it byte for byte.
cogit reflog expire main --expire 1100000001 --apply
tail -1 original-log >expected
cmp expected .cogit/logs/refs/heads/main
cmp original-head .cogit/logs/HEAD
test "$(cogit rev-parse 'main@{0}')" = "$last"
test "$(cogit rev-parse 'main@{1}')" = "$(g rev-parse 'main@{1}')"
test "$(cogit rev-parse 'main@{1}')" = "$first"
```

Why is the earlier commit still selectable? The first **surviving** movement has both an old and a new ID. The record count is not always the number of retrievable values.

## Read, decide, publish

1. [Read the log](../src/refs/reflog.rs) in append order. Parse the entire bounded file, including records without a tab and message. Never silently skip a damaged tail. `@{0}` after a name means its current live value, even with an empty log. Positive indices run backwards in file order. One step before the first retained movement may use its nonzero old ID. A branch shadowed by a tag needs the full `refs/heads/...` spelling. These are numeric selectors, not time expressions.
2. [Plan expiry](../src/refs/reflog/expire.rs) for one live HEAD or direct local branch. Cutoffs are absolute Unix seconds, not durations. `--expire T` removes movements timestamped **strictly before** T. `--expire-unreachable U` also selects older-than-U movements if either nonzero endpoint is outside the relevant commit history. For a branch, start from its tip; for HEAD, use current refs, including commit tags, not the undo cursor. Zero disables the corresponding rule. Git can supply policy defaults; cogit requires an explicit cutoff and never expires logs automatically.
3. Preview is the default; `--dry-run` makes it explicit. The report includes the original ordinal, endpoints, timestamp, reason and message. `--apply` computes a **fresh** plan under locks, not a promise to replay a previous preview. Stop other writers, including native Git, and review a new preview if anything changed. Survivors are not renumbered on disk or rewritten to connect gaps. Display indices can change. The branch itself does not move.
4. On [reftable](internals-reftable.md#expire-a-log-without-moving-its-tip), publish one table of tombstones. On files, [publish one log](../src/refs/reflog/rewrite.rs) under ref and log locks. The [maintenance guard](../src/gc.rs) validates the repository and checks for drift. Sync the candidate, verify both files, then exchange them atomically. Refuse unsupported filesystems. Until the new log is durable and both sides verify, the original may be at the lock name. On interruption **preserve both copies and every lock**, stop writers, back up everything and inspect before taking further action. Do not infer which copy is older from its name alone. `recover` does not repair or reverse expiry.

## Costs and consequences

For L bytes the selector reads and parses O(L) input into O(L) memory. The files backend limits a log to 16 MiB. The naive alternative of truncating a prefix fails under clock skew. Filtering reads the whole log and can write almost as many bytes, plus syncs. The ancestry walk for V commits and E edges takes O((V + E) log(V + 1)) ordered-set work, plus ref peeling and object reads. Even an age-only preview pays for a full repository inventory and integrity check, including stored objects, so the log size alone cannot predict latency.

Expiry removes **records**, not objects. It has no undo entry. Even after the last reference expires, [cogit gc](internals-gc.md) retains every commit and annotated tag and the objects reachable from them. Only unmarked trees and blobs are eligible for collection. Surviving reflog entries, backups, shelves and operation history also protect objects. Use `cargo test --locked --test reflog` to compare [surviving bytes with native Git](../tests/reflog.rs), including equal timestamps, tagged histories, malformed inputs, locks and GC. `cargo test --locked --lib reflog` exercises the publication boundary.
