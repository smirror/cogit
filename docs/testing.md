# Testing cogit

[Feature guides](README.md) · [Full CI checks](../README.md#development-and-verification) · [Supported Git formats](../README.md#compatibility)

Run tests from the cogit source root with Rust and Git installed. To check an interrupted operation in **your own repository**, follow the [recovery guide](recovery.md#verify-the-result) instead. The tests use temporary repositories, not your files.

## Run a focused check

```sh
# Check that Git and cogit can take turns writing the same repository.
cargo test --locked --test interop

# Check one behavior: editing a file after tracking it saves the latest bytes.
cargo test --locked --test tracking track_once_saves_current_bytes_not_untracked_neighbors

# Exercise interrupted operations without damaging a real repository.
cargo test --locked --lib workspace::tests
```

For another integration suite, use the filename under `tests/` without `.rs` after `--test`. For example, `tests/merge.rs` becomes `cargo test --locked --test merge`.

## Find a test by feature

| What do you want to check? | Tests |
| --- | --- |
| Initialization, repository discovery and separation from `.git` | [CLI](../tests/cli.rs), [repository](../tests/repository.rs), [format checks](../tests/repository_format.rs) |
| Local/global identity and environment overrides | [Config](../tests/config.rs) |
| Moves, historical restores and integrity checks | [File operations](../tests/file_ops.rs), [check](../tests/check.rs) |
| Graphs, tags, branch changes and comparing a revision | [Names](../tests/names.rs) |
| Local history, interruptions and shelf conflicts | [Operations](../tests/operations.rs), [cursor](../src/workspace/operations.rs), [shelf](../tests/shelf.rs) |
| Missing index, native Git tags and index-only shelf conflicts | [Operation safety](../tests/operation_safety.rs) |
| Blob IDs, binary files, corrupt or truncated objects | [Object store](../tests/object_store.rs) |
| Tree and commit encoding, parent order and timestamps | [Trees](../tests/tree.rs), [commits](../tests/commit.rs) |
| Tracking, selective saves, forgetting files and Git intent-to-add | [Tracking](../tests/tracking.rs) |
| Incremental trees, save races and reducing lock hold time | [Git comparison and races](../tests/incremental.rs), [performance study](save-cost.md) |
| Current position and read-only undo readiness | [Context](../tests/context.rs) |
| Index encoding, legacy picks, status and diff | [Index](../tests/index.rs), [staging](../tests/stage.rs), [pick and save](../tests/pick_save.rs), [daily commands](../tests/daily.rs) |
| Inspecting a save, rewriting a local tip, preserving files and backup refs | [Show, amend and unsave](../tests/save_history.rs) |
| History traversal and concurrent ref updates | [History](../tests/history.rs), [refs](../tests/refs.rs) |
| Switching, restoring files and refusing unsafe merges | [Branches](../tests/branches.rs), [merges](../tests/merge.rs) |
| Interrupted writes and recovery before or after HEAD moves | [Workspace unit tests](../src/workspace.rs) |
| Alternating Git and cogit writes, missing objects and `git fsck` | [Interoperability](../tests/interop.rs) |

## How the Git comparisons work

The [test harness](../tests/common/mod.rs) isolates the home directory and Git configuration and fixes author, committer and timestamps. Those fields affect commit IDs, so both tools must use the same values for a byte-for-byte comparison.

The [interoperability suite](../tests/interop.rs) starts with a SHA-1 repository created by Git. It disables automatic line-ending conversion and garbage collection so the comparison uses the original file bytes and loose objects. It also distinguishes a dangling blob from a missing reachable object: only the latter means a saved snapshot is incomplete.
