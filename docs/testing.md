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

The [Rust workflow](../.github/workflows/rust.yml) runs checks on Ubuntu and macOS. A separate Linux job builds the pinned 0.15.0 source, runs the entire course including the synthetic transfer and upgrade exercises, and [holds a real Git transaction open across a release-build save](../scripts/check_save_interop.py). A competing save must not publish. The explicit retry must follow Git's new tip.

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
| Real local Git transfers, preservation, rejection and explicit retry | [Matrix](../tests/local_transfer.rs), [boundaries](../tests/transfer_boundaries.rs), [fault lab](../scripts/lab_transfer.py) |
| Overview, context and actual saved bytes | [Guidance tests](../tests/ux_guidance.rs), [five scripted tasks](../scripts/check_tasks.py), [separate human study](usability.md) |
| Interrupted writes and recovery before or after HEAD moves | [Workspace unit tests](../src/workspace.rs) |
| Alternating Git and cogit writes, missing objects and `git fsck` | [Interoperability](../tests/interop.rs) |

## Test an implementation lab

These suites exercise the [local labs](internals.md) using binaries built from this checkout. Run, for example, `cargo test --locked --test index_cache`. Start by predicting the result without the optimization, then check that the shortcut agrees or refuses unsafe input.

| Question | Focused suites |
| --- | --- |
| Can a recent edit or stale subtree ID fool the cache? | [index_cache](../tests/index_cache.rs) |
| What if the shared base is missing or a skipped path reappears? | [split_index](../tests/split_index.rs), [sparse](../tests/sparse.rs) |
| Is the edit script shortest? Are move matches unique? | [delta_diff](../tests/delta_diff.rs) |
| Do merge bases and conflict stages match Git's? | [merge_lab](../tests/merge_lab.rs) |
| Which ID wins when loose and packed names disagree? | [refs_lab](../tests/refs_lab.rs) |
| Can Git reconstruct a delta without loose objects? | [pack](../tests/pack.rs) |
| Can a shelf and redo survive repacking and reclamation? | [gc](../tests/gc.rs) |
| Can a stale graph or Bloom false positive change path history? | [graph](../tests/graph.rs) |
| Which checkout survives a stopped cherry-pick or rebase? | [replay](../tests/replay.rs) |

Review the shell examples first. In a trusted checkout, `python3 scripts/check_readme.py` checks local links, anchors and the [curriculum](curriculum.md), builds the debug CLI and runs the README and feature guides in temporary repositories. It checks the install command's spelling, not an installation. The Zsh example is reported as skipped if Zsh is absent. To require both Bash and Zsh, run `python3 scripts/check_guides.py` after building the debug CLI.

For the separate course and implementation recipes, run `python3 -B scripts/check_internals.py` for all 19 chapters, or add `--only merge` for one. For the [upgrade exercise](readiness.md#reproduce-the-local-checks), add `--baseline "$OLD"` with `OLD` set to the absolute path to a separately built 0.15.0 CLI. Do not use the earlier save-timing control for this comparison. [Cross-format tests](../tests/internals.rs) and [preservation regressions](../tests/preservation.rs) exercise combined failures. Always use disposable data for destructive cases.

## How the Git comparisons work

The [object-format lab](internals-hash.md) exercises both hashes. Run `cargo test --locked --test hash_workflow` for both ref backends, interrupted cursor publication, SHA-256 GC and worktree recovery. Use Git with `git refs verify` and reftable support (tested with 2.54).

The [test harness](../tests/common/mod.rs) isolates the home directory and Git configuration and fixes author, committer and timestamps. Those fields affect commit IDs, so both tools must use the same values for a byte-for-byte comparison.

The [interoperability suite](../tests/interop.rs) starts with a SHA-1 repository created by Git. It disables automatic line-ending conversion and garbage collection so the comparison uses the original file bytes and loose objects. It also distinguishes a dangling blob from a missing reachable object: only the latter means a saved snapshot is incomplete.
