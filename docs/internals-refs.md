# What moved, and what still has a name?

[Internals](internals.md) · [Branches](branches.md) · [Operation history](operations.md) · [Recovery](recovery.md)

A commit stores parents, not the branch that once pointed to it. A checkout can change `HEAD` **without changing the commit**. And deleting a file under `refs/` need not delete a name. The invariant is that every reader, writer and recovery check must agree on the **effective** value of a ref, independent of its storage layout.

| Need | Naive approach | Git files backend | cogit experiment |
| --- | --- | --- | --- |
| Explain a movement | Walk commit parents or rewind undo history | [Reflogs](https://git-scm.com/docs/git-reflog) record old and new IDs per name | Append a Git record even for undo/redo. [The cursor](../src/workspace/operations.rs) separately records index and file preimages. |
| List many names | Open a file per name | [pack-refs](https://git-scm.com/docs/git-pack-refs) stores many refs in one sorted file; new loose tips override it | [Parse and validate a bounded snapshot](../src/refs/packed.rs), merge exact names, then sort. No cached lookup index. |
| Describe a release | Put a message in the ref file, breaking ID readers | [Annotated tags](https://git-scm.com/docs/git-tag) are objects. A lightweight tag is just a ref. | [Encode a tag](../src/object/tag.rs), hash the framed bytes, point the ref at **that object**, and follow its typed edges only when peeling. |

## Run it and compare against Git

From the source root, build once. The script below uses an empty temporary HOME, a fixed identity and an isolated repository. Git is an oracle, never invoked by the Rust implementation.

```sh
cargo build --locked --release
(
  set -eu
  bin=$PWD/target/release/cogit
  d=$(mktemp -d)
  trap 'rm -rf -- "$d"' EXIT
  trap 'exit 1' HUP INT TERM
  mkdir "$d/home" "$d/work"
  cd "$d/work"
  env -i PATH="$PATH" HOME="$d/home" GIT_CONFIG_NOSYSTEM=1 LC_ALL=C BIN="$bin" sh <<'LAB'
set -eu
export GIT_AUTHOR_NAME=Lab GIT_COMMITTER_NAME=Lab
export GIT_AUTHOR_EMAIL=lab@example.org GIT_COMMITTER_EMAIL=lab@example.org
export GIT_AUTHOR_DATE=2000-01-01T00:00:00Z GIT_COMMITTER_DATE=2000-01-01T00:00:00Z
c() { "$BIN" "$@"; }
g() { git --git-dir=.cogit --work-tree=. "$@"; }
c init
printf 'content\n' > a
c track a
c save root
c tag -a release -m first
c switch review
c switch main
test "$(c reflog)" = "$(g reflog --format='%H %gD: %gs' HEAD)"
test "$(c cat-file -p release)" = "$(g cat-file -p release)"
test "$(c rev release)" != "$(c rev 'release^{}')"
test "$(c rev 'release^{commit}')" = "$(g rev-parse HEAD)"
refs=$(g show-ref -d)
c pack-refs --all
cat .cogit/packed-refs
test ! -f .cogit/refs/tags/release
test "$refs" = "$(g show-ref -d)"
c tag -d release
c undo
test "$refs" = "$(g show-ref -d)"
g fsck --strict
LAB
)
cargo test --locked --test refs_lab
python3 -B scripts/lab_refs.py target/release/cogit
```

Look for `^<id>` just after `refs/tags/release`: the preceding line names the tag object, the caret line caches its ultimate target. Compare `cogit rev release` with `cogit rev 'release^{}'`. [Resolution](../src/refs.rs) checks the actual target type at every hop, not the cache. `^{commit}` additionally requires a commit. The tag payload consists of `object`, `type`, `tag` and `tagger` lines, one empty line and the message bytes. The object header `tag <payload length>\0` participates in the hash; `cat-file -p` omits it.

## Publication and failure cases

- [A reflog line](../src/refs/reflog.rs) is `old-id new-id name <email> seconds ±HHMM<TAB>message<LF>`. Forty zeroes stand for absence. `cogit reflog` reads `logs/HEAD`; `cogit reflog main` reads `logs/refs/heads/main`. A switch logs HEAD even at equal IDs. Advancing the checked-out branch logs both. Index-only changes, previews, failed comparisons and packing do not move refs. `update-ref` does not touch the undo cursor. cogit also retains per-tag and deletion records, unlike Git's default policy.
- Only a **missing** loose name allows fallback. Malformed, linked or nonregular files are errors. A conflicting packed prefix such as `topic` versus `topic/x` cannot become a directory just because `topic` is not currently loose. Ambiguous branch/tag short names require full refs. Writers lock and compare the expected effective values, including symbolic targets.
- On case-insensitive APFS, opening `Main` can find `main`, but a packed lookup compares bytes. cogit checks the spelling of each opened directory and leaf using the descriptor's `F_GETPATH` result, not a walk of the namespace. Thus `switch Main` cannot silently write the wrong symbolic target, and `group/new` cannot reuse a directory named `Group`. Packing locks HEAD and checks its resolved target against the proposed snapshot **before** publication or pruning. A pre-existing misspelled HEAD stops packing instead of becoming an unborn branch.
- `pack-refs` and `pack-refs --all` both compact all direct refs, not objects. Keep symbolic names loose. Hold `packed-refs.lock`, sync and rename a separate staged snapshot, then lock, reread and prune each unchanged loose file. An interruption may leave redundant loose files; they still win. For deletion, remove the packed shadow **before** unlinking the loose name, under both locks. Otherwise an obsolete tip could reappear. Undo restores the exact object ID, not necessarily the same physical layout.
- Before checkout writes any file, index or journal, it validates the reflog identity and opens the required append handles. An existing-branch switch needs only `logs/HEAD`; a fast-forward needs the branch log too. An invalid date or unwritable log now stops the operation before publication. Index-only operations need neither a reflog nor an identity.
- Publish rename destinations before HEAD, and remove the old name last. A partial multi-name change is not atomic. Recovery compares the complete effective before/after sets, refuses a mixed result and never infers success from a log line. A crash between ref publication and appending/syncing its log can leave missing or partial records. `recover` locks the refs without opening their logs or parsing a committer identity. It neither repairs nor duplicates records. An incomplete last line still blocks the next append; preserve the file for inspection. Do not discard a recovery journal or another writer's lock. [The tests](../tests/refs_lab.rs) recreate an interruption between ref and cursor publication, then let Git repack before recovery.

## Costs, measured rather than inferred from file count

[Lab script](../scripts/lab_refs.py), release build on macOS arm64, Rust 1.101.0, Git 2.54.0. Each fixture has one annotated tag and the remaining refs are branches at one commit. Cells show elapsed milliseconds / peak child RSS in decimal MB (`wait4`), including process startup. For reads these are medians of six runs after one warmup. Packing is a single destructive-layout pass per fixture. Local raw data: `target/internals/refs-review.jsonl`.

| Names | Loose lookup | Packed lookup | Loose branch list | Packed branch list | Pack and prune | Loose → packed payload bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 3.10 / 3.51 | 3.02 / 3.69 | 6.92 / 3.65 | 3.12 / 3.72 | 39.02 / 4.03 | 4,100 → 6,378 |
| 1,000 | 3.23 / 3.50 | 3.87 / 3.98 | 45.28 / 3.92 | 4.43 / 4.19 | 326.18 / 4.78 | 41,000 → 63,078 |

These are logical bytes, **not** filesystem blocks or measured physical I/O. A loose tip costs one 41-byte payload; filenames live in directory entries. Packing embeds the names, increasing payload bytes while replacing many opens with a sequential read. At 1,000 names listing got faster, but one full-name lookup got slower: cogit builds a validated ordered map from scratch on a packed fallback. For `N` bounded-length names that's O(N log N) time and O(N) memory, versus one loose file for a direct hit. Repeated independent resolutions can reparse the same file. Packing also reads the objects to peel them and takes O(N) loose-file lock/unlink operations. Deleting one packed name rewrites the snapshot.

The first HEAD log line measured 135 bytes, the tag payload 124 bytes. Appending checks the previous last byte and writes one line per affected name, independent of prior log length. Display reads the whole log, taking linear time and memory in input plus formatted output. Peeling reads one object per edge plus the starting object, retaining only adjacent objects in memory.

## Limits

This chapter uses the SHA-1 Git files layout. Compare [reftable](internals-reftable.md) in a separate repository. UTF-8 names, conservative case and prefix checks, 16 symbolic-chain entries or tag edges, 16 MiB packed snapshot and 16 MiB per reflog display. See [numeric selectors and explicit expiry](internals-expiry.md). No date selectors, signing or signature verification. Logs use `GIT_COMMITTER_*` with a `cogit <cogit@localhost>` and current UTC fallback; tag creation uses the usual committer configuration. `-m` implies `-a`; no editor is launched. Decoding requires a canonical header with tagger; stored message bytes are not recoded. Creation and reversible deletion are limited to tags that peel to commits. Native blob/tree tags can be inspected, not deleted. Back up the repository before using other tools: Git does not know the local undo cursor.
