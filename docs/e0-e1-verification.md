# CoGit E0/E1 verification evidence

Scope: Issues #32/#33 only. No push, tag, or GitHub code publication.

## Final code verification

The following commands were run on source commit `0b7df1f2d0b7ccaaa6323bc771eb08bdb9b29075`:

```text
$ cargo fmt --all -- --check
exit: 0 (no output)

$ cargo clippy --locked --all-targets --all-features -- -D warnings
exit: 0
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.06s

$ cargo test --locked --all-targets --all-features
exit: 0
unit lib: 0 passed, 0 failed
unit bin: 0 passed, 0 failed
integration cli: 8 passed, 0 failed
integration object_store: 8 passed, 0 failed
integration repository: 2 passed, 0 failed

$ cargo build --locked
exit: 0
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.32s
```

`trailing_bytes_after_a_complete_zlib_stream_are_rejected` specifically appends bytes after a valid zlib member and requires `InvalidData`. `src/object/store.rs` now uses `bufread::ZlibDecoder` and compares the decoder's consumed compressed-byte count with the opened file length.

## Native Git sandbox

A `TemporaryDirectory` sandbox was created and automatically removed. It initialized `.cogit`, compared binary blob IDs, verified `hash-object` without `-w` did not create an object, verified aliases, then checked both CoGit-write/Git-read and a fresh Git-write/CoGit-read.

```text
sandbox: CoGit init; non-writing hash; hash/cat aliases; CoGit→Git read; fresh Git→CoGit read: PASS
HEAD before/after: 0b7df1f2d0b7ccaaa6323bc771eb08bdb9b29075 / 0b7df1f2d0b7ccaaa6323bc771eb08bdb9b29075
worktree porcelain before/after:
  ?? .pi/.goals-pool-snapshot.json
  ?? .pi/goals/.goal-ledger-checkpoint.json
  ?? .pi/goals/active_goal_2026122801243941_my626pyt-95ontf.md
  ?? .pi/goals/goal_events.jsonl
tracked diff sha256 before/after:
  e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
  e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
temporary sandbox automatically removed: True
```

## Commit diffs and isolated snapshot checks

For each immutable commit below, `git diff-tree --no-commit-id --name-status -r` was inspected. Each commit tree was also extracted into its own temporary directory and checked with the three required Cargo commands. `2a76682` was given the lockfile/toolchain files that existed untracked in the original E0 worktree before `a475b06` tracked them. All snapshot checks passed; integration suite counts are CLI/object_store/repository.

| Commit | Changed paths | Snapshot checks |
| --- | --- | --- |
| `2a76682` | `Cargo.toml`, `README.md`, `src/cmd/hash_object.rs`, `src/cmd/init.rs`, `src/lib.rs`, `src/main.rs`, `src/object/mod.rs`, `src/repository.rs`, `tests/cli.rs`, `tests/common/mod.rs`, `tests/repository.rs` | fmt PASS; Clippy PASS; tests 7/0, 0/0, 2/0 |
| `a475b06` | `.github/workflows/rust-clippy.yml`, `.github/workflows/rust.yml`, `.gitignore`, `Cargo.lock`, `rust-toolchain.toml` | fmt PASS; Clippy PASS; tests 7/0, 0/0, 2/0 |
| `69d02dc` | `Cargo.lock`, `Cargo.toml`, `src/cmd/hash_object.rs`, `src/object/blob.rs`, `src/object/id.rs`, `src/object/mod.rs`, `src/object/object.rs` (deleted), `src/object/store.rs`, `tests/common/mod.rs`, `tests/object_store.rs` | fmt PASS; Clippy PASS; tests 7/0, 5/0, 2/0 |
| `c05a9ac` | `README.md`, `src/cmd/cat_file.rs`, `src/cmd/hash_object.rs`, `src/cmd/mod.rs`, `src/main.rs`, `tests/cli.rs`, `tests/common/mod.rs` | fmt PASS; Clippy PASS; tests 8/0, 5/0, 2/0 |
| `c9a56cc` | `src/object/store.rs`, `tests/common/mod.rs`, `tests/object_store.rs` | fmt PASS; Clippy PASS; tests 8/0, 7/0, 2/0 |
| `8aacab7` | `README.md`, `src/main.rs`, `tests/cli.rs` | fmt PASS; Clippy PASS; tests 8/0, 7/0, 2/0 |
| `0b7df1f` | `src/object/store.rs`, `tests/object_store.rs` | fmt PASS; Clippy PASS; tests 8/0, 8/0, 2/0 |

The implementation commits were tested before commit in the working session; the isolated snapshot runs above provide reproducible per-commit results. The `a475b06` commit contains only lock/toolchain/CI/ignore changes; its source tree was identical to the E0 tree already checked before `2a76682`.

## Historical worktree status before the first evidence document

```text
## main...origin/main [ahead 7]
?? .pi/
```

The `.pi/` files are goal-tooling state and were not staged or committed.

## Audit addendum: final code and evidence commits

The evidence-document commit `69201a0` changed exactly `A docs/e0-e1-verification.md`. Immediately after that commit, the observed status was:

```text
## main...origin/main [ahead 8]
?? .pi/
```

The subsequent checksum-truncation commit `734b74c` changed exactly:

```text
M src/object/store.rs
M tests/object_store.rs
```

Before committing `734b74c`, the exact required Cargo checks passed: `cargo fmt --all -- --check` (exit 0), `cargo clippy --locked --all-targets --all-features -- -D warnings` (exit 0), and `cargo test --locked --all-targets --all-features` (exit 0; CLI 8, object_store 9, repository 2; 19 integration tests total). The new parameterized case accepts the matching zlib member and rejects variants missing 1, 2, or all 4 Adler-32 checksum bytes. Existing tests separately cover appended bytes, mismatched identity, and unknown OIDs.

After `734b74c` and before this audit addendum was written, observed status was:

```text
## main...origin/main [ahead 9]
?? .pi/
```

`git diff-tree --no-commit-id --name-status -r` and `git status --short --branch` were used for these records. This addendum supersedes the earlier `0b7df1f` / ahead-7 status as the latest code/evidence state.
