# Roadmap and maintenance

[Feature guides](README.md) · [Changelog](../CHANGELOG.md) · [Supported formats](../README.md#compatibility)

## What you can learn today

The [course](course.md) follows one idea from a file on disk to a commit another repository can read. You can [predict the saved bytes](tracking.md#predict-the-next-save), [construct the objects yourself](../README.md#build-a-commit-by-hand), trace the [Rust implementation](lab-map.md) and [reconcile two writers](internals-transfer.md#capstone-create-edit-rescue-reconcile) using a trusted local Git peer. The goal is to explain the result with evidence from both tools, including what happens when a command fails.

## Open questions

| Question | What we know | What would answer it |
| --- | --- | --- |
| Can a learner explain the model? | The course includes predictions, Git comparisons and recovery exercises. | Ask a reader to explain an unfamiliar edit, trace it to Rust and show which bytes can be restored. |
| Is the workflow easier to use than Git? | [Scripted tasks](usability.md#automated-comparison-not-a-participant-study) verify program behavior, not human understanding. | Compare predictions, mistakes and recovery with [beginners and experienced Git users](usability.md). No participant results yet. |
| What could a stable release promise? | [APFS and ext4 trials](readiness.md#linux-and-macos-results) exercised preservation and recovery with the same implementation. | Test a distinct candidate on both filesystems, including full-disk failures and upgrades from 0.16.0. Review the [proposed scope](compatibility.md#recommended-first-guarantee) and [release criteria](readiness.md#evidence-required-before-a-stable-release). |

The lessons are available now. A 1.0 compatibility promise is a separate decision. The project does not aim to reproduce every Git command, and the local transfer exercise does not require a network service.

## Milestones

- **0.1 — read the storage.** The [original learning plan](https://github.com/smirror/cogit/issues/30) covered loose objects, refs, the index, local branches and whole-file merges. Git can inspect the resulting repository with `--git-dir=.cogit`.
- **0.2 — work with it.** Register files once, save selected changes, move and restore paths, inspect history and manage names. Practice recovering from a mistaken operation, setting work aside and checking storage without changing it. Configure the CLI independently of Git.
- **0.3 — implement and measure the internals.** Follow the [implementation labs](internals.md) through cached trees, split and v4 indexes, sparse checkout, diff and text merge, packed refs and reflogs, packs and deltas, GC, commit graphs and local replay. Inspect packs with `verify-pack`. [Sparse index](internals-sparse.md#sparse-index) and [medium-size saves](save-cost.md) show that reducing storage, latency and CPU are different goals.
- **0.4 — merge across file moves.** Compare [three-way merging after rename detection](internals-merge.md#when-an-edit-follows-a-move) with the path-only control, including ambiguous candidates and the unmerged stages.
- **0.5 — merge a history with more than one best base.** Construct a [criss-cross history](internals-merge.md#two-best-bases), then compare real common ancestors with a recursively synthesized snapshot.
- **0.6 — trace individual lines.** [Blame](internals-blame.md) combines parent order, rename detection and shortest edit scripts to attribute saved text.
- **0.7 — edit a private series.** [Interactive rebase](internals-interactive.md) reorders, combines and splits local changes while keeping the original checkout until publication.
- **0.8 — retain movements deliberately.** Use [numeric selectors and explicit expiry](internals-expiry.md) to distinguish reflog positions, reachability and undo history.
- **0.9 — update the history index in layers.** [Split commit graphs](internals-graph.md#append-a-layer) reuse previous layers and compare incremental writes with consolidation.
- **0.10 — find objects across packs.** [Multi-pack indexing](internals-midx.md) maps each unique object ID to a verified location and tests stale hints and repacking.
- **0.11 — publish refs and logs together.** [Reftable](internals-reftable.md) stores sorted records in a stack, masks old keys with tombstones and compacts the stack without changing live names.
- **0.12 — follow an object ID through the store.** [Native SHA-256](internals-hash.md) changes tree entries, ref and log values, indexes, pack trailers, history layers and recovery records together. Compare the same workflow with the default SHA-1 layout.

- **0.13 — collect objects under reftable.** [GC](internals-reftable.md#collect-objects-without-compacting-refs) keeps objects reached only by log records and validates the closed stack before publication.

- **0.14 — expire reftable movements.** [Expiry](internals-reftable.md#expire-a-log-without-moving-its-tip) shares the files policy and publishes one table of deletion records.

- **0.15 — change the hash by copying.** [Conversion](internals-convert.md) rebuilds objects in dependency order and translates the operation history into a separate repository.

- **[0.16](https://github.com/smirror/cogit/releases/tag/v0.16.0) — follow a branch across a local pipe.** [Transfer](internals-transfer.md) separates discovery, fetching, integration and publishing. See the [project roadmap](https://github.com/smirror/cogit/issues/78) for the related CLI and teaching work.

- **0.17 — predict a save and verify it.** The [curriculum](curriculum.md) connects each lesson to Rust and Git. [Executable guide checks](testing.md) and [preservation results on 0.16.0 sources](readiness.md#linux-and-macos-results) distinguish verified behavior from open questions about usability and compatibility.

## Choose a practice repository

| Choice at initialization | What to compare | Boundary |
| --- | --- | --- |
| Default: SHA-1 and files | Original loose and packed names, ledger, save and undo; [paired save results](save-cost.md#medium-repositories-the-030-comparison) | Existing repositories keep their format; previous versions need not understand newer optional indexes. |
| `--object-format=sha256` | 64 instead of 40 hex digits, 48 instead of 36 bytes per graph commit row | Both hashes support files, split and sparse indexes, packs, MIDX and commit graphs. `convert` writes the other format to a new directory, never in place. |
| `--ref-format=reftable` with either hash | One manifest rather than separate names and logs; [Git interoperability and compaction](internals-reftable.md) | GC and time-based expiry require an idle, fully accounted stack. |

Use `git --git-dir=.cogit rev-parse --show-object-format` and `git --git-dir=.cogit rev-parse --show-ref-format` with recent Git. `init` cannot change either choice. To try another reference backend, start a new practice repository. To keep history while switching hashes, use [a verified copy](internals-convert.md). Before upgrades stop all writers and back up the worktree and **all** of `.cogit`, including operation records, shelves, shared indexes and optional metadata. Verify a separate restored copy with the matching CLI and `check --full`. Git's `fsck` is a useful comparison, but Git does not protect cogit-only undo roots. Never run Git pruning as a migration step. Follow [recovery](recovery.md) after an interrupted operation.

Maintenance priorities are reproducible data-loss reports, interruption tests, diagnostics, compatibility, dependency updates and executable examples. There is no scheduled publication or automatic migration.

## Feature releases

Each new user-facing feature gets a separate minor version, resetting the patch number. Reserve patch releases for fixes. Change the package version in `Cargo.toml`, refresh `Cargo.lock` without unrelated dependency updates, add a dated `CHANGELOG.md` entry and update the affected English guides and compatibility table. Include changes since the **last public tag**, not just the current branch. A checkout can precede publication; the GitHub release page is the authority on published tags.

For example, for the feature following `v0.2.1`, build with `cargo build --release --locked` and run `python3 scripts/check_version.py --feature-from v0.2.1 --tag v0.3.0 --binary target/release/cogit` (Python 3.11+). Use the actual previous and proposed tags for subsequent releases. CI also checks that the manifest, lockfile, changelog and CLI agree. The checker never pushes, installs or publishes anything.

Run the [test suites](testing.md) and the upgrade lab against a saved copy of the previous CLI. Verify the PR head, checks and merged `main` commit, then verify its CI. With publication authorized, tag that exact commit and publish its notes. Compare the remote tag, release page and version before updating an installed binary. Preserve the previous executable; stage and verify its replacement on the same filesystem, switch by rename, then run `--version` and exercise the feature via the normal entry point in a disposable repository. Restore the saved executable if the smoke test fails. Restoring a CLI does not downgrade an on-disk format: keep a full backup before migrating real data.

## Maintenance policy

The [draft compatibility contract](compatibility.md) separates proposed 1.x behavior from experiments. Check the [copy and rollback procedure](compatibility.md#rehearse-on-a-copy) before testing a new version.

Use the latest published version in a practice repository. Older tags remain
available for study; fixes target `main` and ship under a new version. We keep
`track` / `forget` / `save` and the [compatibility commands](cli.md) working.
A change that affects existing data must explain the format, migration and
recovery implications. For a bug report, include your OS, cogit and Git versions
and a minimal reproduction with disposable files. Never post private objects.

Contributors should include a focused regression test, a failure case for any
write operation and an English guide update. Run the [same checks as CI](testing.md)
before proposing a change. Releases use Cargo and GitHub tags; verify the CLI
version against the tag and the tested `main` commit.

This is a teaching tool for local repositories, not a Git replacement or a
backup system. Packfiles, line merges and linear rebase are now local learning
topics, not a commitment to implement every Git mode. The local protocol lab uses Git subprocesses, not network endpoints. Networking, a database
and background maintenance remain out of scope. We prefer small examples whose
bytes and failure modes can be compared directly with Git.
