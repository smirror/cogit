# Roadmap and maintenance

[Feature guides](README.md) · [Changelog](../CHANGELOG.md) · [Supported formats](../README.md#compatibility)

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

Next topic: SHA-256 repositories, not yet supported. Maintenance prioritizes reproducible data-loss reports, interruption tests, diagnostics, compatibility, dependency updates and executable examples. No release date is promised.

## Feature releases

Each new user-facing feature gets a separate minor version, resetting the patch number. Reserve patch releases for fixes. Change the package version in `Cargo.toml`, refresh `Cargo.lock` without updating dependencies, add a dated `CHANGELOG.md` entry and update the affected English guides and compatibility table. Include changes since the **last public tag**, not just the current branch. A checkout can precede publication; the GitHub release page is the authority on published tags.

For example, for the feature following `v0.2.1`, build with `cargo build --release --locked` and run `python3 scripts/check_version.py --feature-from v0.2.1 --tag v0.3.0 --binary target/release/cogit` (Python 3.11+). Use the actual previous and proposed tags for subsequent releases. CI also checks that the manifest, lockfile, changelog and CLI agree. The checker never pushes, installs or publishes anything.

Run the [test suites](testing.md) and the upgrade lab against a saved copy of the previous CLI. Verify the PR head, checks and merged `main` commit, then verify its CI. With publication authorized, tag that exact commit and publish its notes. Compare the remote tag, release page and version before updating an installed binary. Preserve the previous executable; stage and verify its replacement on the same filesystem, switch by rename, then run `--version` and exercise the feature via the normal entry point in a disposable repository. Restore the saved executable if the smoke test fails. Restoring a CLI does not downgrade an on-disk format: keep a full backup before migrating real data.

## Maintenance policy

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
topics, not a commitment to implement every Git mode. Networking, a database
and background maintenance remain out of scope. We prefer small examples whose
bytes and failure modes can be compared directly with Git.
