# Changelog

## 0.17.1 — 2027-01-01

### Read packed repositories without reloading each pack

- A command now reuses [verified packs](docs/internals-pack.md#limits-and-cost) instead of loading the whole pack for every object. In a local sample with 1,500 packed 4 KiB files, `status` fell from 4.60 s to 0.09 s.
- Damage that leaves a file's device, inode, length and change time alone is now found by the next command, not by the rest of the current one. Retained packs and indexes share a 256 MiB limit.
- Listing packed refs, previewing collection and saving picked content also repeat less work.

Command output, exit codes and on-disk formats are unchanged. Rust library callers: `workspace::restore`, `ObjectStore::hash_kind` and `branch::loose_refs` were removed (use `restore_from`, `Repository::hash_kind` and `Repository::ref_names`), `sparse::set_with_index` is now `sparse::set`, and `stage::prepare_save` no longer takes paths.

## 0.17.0 — 2027-01-01

### Learn which bytes survive a save

- Use the [curriculum](docs/curriculum.md) to connect feature guides and 18 implementation labs to Rust source, Git comparisons and self-checks. [Predict the next save](docs/tracking.md#predict-the-next-save) and try the unchanged-pick example in the README.
- Run `python3 scripts/check_readme.py` to check local links, curriculum coverage and executable guide examples. Regression tests also cover exit codes and edits after picking an unchanged file.
- Review the [macOS and Linux preservation results](docs/readiness.md#linux-and-macos-results) on 0.16.0 sources and [check whether a save finished](docs/recovery.md#did-the-save-finish) before retrying after an output error.

This milestone changes teaching materials and verification, not command behavior or on-disk formats. The [compatibility proposal](docs/compatibility.md) remains a draft.

## 0.16.0 — 2026-12-29

### Learn a single-branch Git transfer locally

- Use `ls-remote`, `clone`, `fetch` and `push` with a trusted, disposable local bare Git peer. No URLs, saved endpoints, implicit merges, forced updates or deletes. Push sends the current tip to the **named destination**. Check the peer if confirmation is lost.
- The overview and `context` explain which contents a save would record, which edits remain and when to stop. Explicit staging and `status` output keep their existing semantics.
- Follow the [course](docs/course.md) from a first save through a round trip with Git. The [transfer lab](docs/internals-transfer.md) includes recovery from rejection, a damaged pack, a concurrent ref change and a lost push report.

### Interoperability and recovery

- Release workspace locks explicitly even when a concurrent child inherited the descriptor. Preflight case-only checkout collisions before writing the recovery journal.
- Preserve deleted branch logs across nested name reuse, handle packed-ref expiry and native reftable bisects, and compact long stacks with bounded file descriptors.
- Recognize Git's zero-trailer index and escaped config values, protect native maintenance roots, and preserve damaged graph data during explicit repair. Conversion does not copy hooks and publishes with normal directory permissions; use `umask 077` for a private copy.

## 0.15.0 — 2026-12-29

### Convert a clean repository to the other object format

- `convert --object-format=sha256 ../wide` or `convert --object-format=sha1 ../legacy` writes a verified copy into a new directory, without replacing the original. Both reference backends retain their logical names, reflogs, backups and local operation history.
- Conversion includes unreachable objects and writes loose objects and a standalone index. Allow extra space and keep the copy private. Untracked files and local settings stay in the original. Signed objects, unsupported metadata, incomplete operations, notes and replacement refs are refused.

## 0.14.0 — 2026-12-29

### Expire reftable reflog records

- `reflog expire` now uses the same age and reachability policy for both reference backends. Preview is the default. `--apply` masks the selected keys in one locked reftable update, without moving the tip or rewriting survivors.
- Expiry is permanent and not an undo operation. Back up the complete repository before maintenance.

## 0.13.0 — 2026-12-29

### Collect objects in reftable repositories

- `gc` and `gc --apply` protect live table records and both sides of every surviving log entry, including non-branch names, with either object format. The manifest is locked for the final object-store exchange. The stack itself is not compacted by GC.
- Unlisted tables, mixed backends and foreign locks block collection. Keep a full backup and use only idle disposable repositories.

## 0.12.0 — 2026-12-29

### Choose a native Git object format

- `init --object-format=sha256` creates a SHA-256 repository. SHA-1 remains the default. Both object formats work with files or reftable references.
- Object storage, indexes, refs and logs, packs, MIDX, commit graphs, operation history and recovery use the repository's hash and ID width. Files-based GC checks the same format in its isolated replacement store.
- The new lab compares Git and cogit in both formats. Files-log updates check existing ID widths before appending; oversized or malformed logs may now block a write.

There is no in-place conversion or dual-hash mapping. Older versions cannot read the new format. Keep complete backups; changing the executable or editing the config is not a migration. GC and time-based reflog expiry still require files references.

## 0.11.0 — 2026-12-29

### Store refs and logs in a reftable stack

- `init --ref-format=reftable` opts a new repository into Git-compatible SHA-1 reftables. Files remain the default. There is no in-place conversion.
- Inspect names with `show-ref` and `symbolic-ref`. Reftable writes publish ref and log changes through one locked manifest. `pack-refs --all` compacts the stack. The new lab compares both writers, including deletion records.
- Reftable supports single-entry `reflog delete`, not time-based expiry or GC. Low-level ref edits do not check out files. Back up the entire repository before maintenance. Older binaries cannot read reftable repositories.

## 0.10.0 — 2026-12-29

### Look up objects across packs

- `multi-pack-index write` and `verify` build and validate a Git-compatible single-file MIDX v1. Packed reads try the selected location, verify the object's contents and fall back to individual indexes for unusable hints.
- `pack` refreshes an existing supported MIDX. Collection verifies it and builds a replacement from the surviving objects. Corrupt loose objects are never hidden by a pack lookup.
- The new lab compares 64 packs with and without the extra index, including the cost of loading it. Incremental MIDX chains and bitmap extensions are not supported.

The index is optional. Back up the complete repository before maintenance; older readers may refuse repositories containing the new metadata.

## 0.9.0 — 2026-12-29

### Update commit graphs in layers

- `commit-graph write --split --changed-paths` appends new commits without rewriting previous layers. `--split=replace` consolidates reachable history into one active layer. `commit-graph verify --split` checks the chain against stored objects.
- History queries follow cross-layer parents and use available changed-path filters. Invalid optional graphs fall back to traversal. Collection also validates retired layers.
- The executable comparison measures new bytes and time for append versus consolidation. Smaller writes do not remove the cost of verifying older layers.

Single-file graphs remain supported. Back up the complete repository before conversion. Old layers are retained for readers; consolidation does not reclaim their space. Readers predating split support may refuse maintenance.

## 0.8.0 — 2026-12-29

### Resolve and expire reflog entries

- Resolve numeric `HEAD@{n}` and branch selectors in revision-taking commands. Movement order, not timestamps or parent count, determines the result.
- Preview `reflog expire NAME --expire SECONDS` or `--expire-unreachable SECONDS` using absolute Unix cutoffs. Only explicit `--apply` can rewrite a log. One invocation affects one log, never the ref or the object store. There is no automatic expiry.
- The new lab compares retained records with Git, explains reachability and demonstrates the cutoff boundary. Publication requires a filesystem supporting atomic exchange.

No migration is required. Back up the entire repository before maintenance. Expiry is not undoable and can change what a later GC retains. Preserve interrupted transactions for inspection.

## 0.7.0 — 2026-12-29

### Edit an unpublished local series

- Print `rebase --plan BASE`, reorder the full IDs and use `pick`, `fixup` or `edit`. Start with `rebase BASE --todo FILE --unpublished`. No shell or editor is launched.
- Split an edit into commits by whole paths with `--continue --split PATH... -m MESSAGE`, then finish with `--continue`. The original checkout remains visible until publication. A completed rewrite retains the original tip and is undoable as one operation.
- Compare the rewritten commit IDs and index with Git in the interactive rebase lab. Merges, implicit drops and hunk-level splits are outside the supported scope.

Back up the complete repository and finish or abort ongoing operations before upgrading. Do not downgrade with a paused interactive replay. Only rewrite unpublished history.

## 0.6.0 — 2026-12-29

### Trace saved lines with blame

- `cogit blame [REV] [--] PATH` reports the originating commit, path and line number alongside each final line. The default is saved HEAD, not unsaved edits.
- Follow unambiguous file moves and both parents of a merge. `--line-porcelain` provides headers, filenames and content for comparison with Git. Repeated lines may admit different correct alignments.
- The read-only walk rejects binary content, missing inputs and excessive work without printing partial answers. The new lab compares a renamed file and a local edit with Git.

No repository migration is needed. Use the matching source guides and keep a complete backup when upgrading.

## 0.5.0 — 2026-12-29

### Merge across criss-cross histories

- `merge --lines` now recursively combines multiple best common ancestors into a virtual snapshot, including clean moves and edits. It never picks an arbitrary ancestor or publishes a synthetic commit.
- Use `merge-base --all` to see the real candidates. Plain `merge` and single-result `merge-base` still require one best ancestor.
- Only final-tip conflicts enter a resolution session. Ambiguous virtual bases, missing inputs, unrelated histories or work beyond the recursion limits stop before checkout. The merge lab compares both ancestor sets and final trees with Git.

No on-disk migration is needed. Finish or abort ongoing operations and back up the repository before upgrading.

## 0.4.0 — 2026-12-29

### Follow a file through a merge

- `merge --lines` now follows unambiguous file moves. An edit on the other side travels to the new name; independent changes to contents and executable mode can combine.
- Inspect rename/delete and divergent-rename conflicts with `ls-files -u`. Resolve every affected path before `merge --continue`, or use `merge --abort`. Occupied destinations are refused before starting a session.
- Compare trees and conflict stages with Git in the merge lab. Tied or over-budget similarity candidates remain separate additions and deletions. Directory moves are not inferred. Plain `merge` and replay retain their previous path rules.

No migration is needed. Finish or abort active operations before upgrading and keep a full backup.

## 0.3.0 — 2026-12-29

### Sparse index and save performance

- Collapse fully skipped directories into Git tree entries with `sparse-checkout set --sparse-index DIR`. Inspect with `ls-files --sparse`. Use `set --no-sparse-index DIR` to expand the index only, or `disable` to restore files too. Split and sparse indexes are alternative layouts.
- Validate distinct objects with up to two readers starting at 512 IDs. In a 1,000-file one-path save the median fell from 94.67 to 86.67 ms, at higher CPU cost. No blob checks, reflog syncs or recovery steps were removed.

### Also included since 0.2.1

- Explore stat hints, cached trees, split indexes, sparse checkout and v4 path compression. Inspect stages and flags with `ls-files -u`, `-t` and `--debug`.
- Compare line diffs, move detection, three-way text merging, packed refs, annotated tags and reflogs with Git. Inspect local cherry-picks and linear rebases.
- Read, write and verify self-contained packs and deltas, inspect reachability before collection, and compare commit-graph queries with full traversal. Follow the executable implementation labs.
- Inspect context and save costs, reuse verified subtrees, and recheck explicit-path saves before publication.

Back up the worktree and the entire `.cogit` directory before upgrading. Older readers may reject new layouts. Use a disposable repository for experiments; restoring an executable alone cannot undo a format change. Do not run Git pruning on cogit data.

## 0.2.1 — 2026-12-29

### Safety fixes

Upgrade from 0.2.0 before using the affected operations. These checks prevent new conflicts; they do not repair existing data loss.

- Refuse a partial index rebuild when a saved tree has files but `.cogit/index` is missing. Recover the complete index from a verified backup first.
- Refuse to delete native Git tags that cannot be restored by undo, including tags pointing to blobs or trees.
- Check shelf paths that change only in the index. A new untracked file in place of a missing registration now blocks unshelve and replay without consuming the shelf.

## 0.2.0 — 2026-12-28

### Everyday work

- Register paths with `track`, stop tracking without deleting with `forget`, and `save` all tracked changes or selected paths. Use bare `cogit` for next steps.
- Move a tracked file with `mv`, restore a path from a revision with `restore --from`, and inspect or edit unpublished saves with `show`, `amend` and `unsave`.
- Preview and reverse local operations with `undo --preview`, `undo` and `redo`. Set tracked changes aside with `shelve` and return to them with `unshelve`.
- Explore `log --graph`, compare a revision with the worktree, manage lightweight tags and rename or delete merged branches.

### Safety and tooling

- `check` verifies reachable loose objects, refs and the index. `check --full` also inspects unreferenced loose objects. Neither command repairs or prunes data.
- Set a repository identity or use `config --global` for cogit-only defaults. Help groups commands by purpose. `completions bash` and `completions zsh` print scripts without editing shell files.
- Existing picks and Git-compatible commit storage remain supported. Local operation records, the single shelf and recovery data live in `.cogit` outside the commit graph. Back up the entire directory; do not run Git pruning or packing on it.

### Install from a source checkout

```sh
cargo install --path . --root . --locked
./bin/cogit --version
```

See the [guides](docs/README.md), [maintenance policy](docs/roadmap.md) and [compatibility limits](README.md#compatibility). No network protocol, packfile support, line merge or rebase is included.

## 0.1.1

English feature guides, executable Git comparisons and maintenance updates.

## 0.1.0

Initial educational release with Git-compatible loose storage and local workflows.
