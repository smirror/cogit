# Changelog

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
