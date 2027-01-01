# Draft compatibility contract

**Proposal for [#77](https://github.com/smirror/cogit/issues/77), not a 1.0 guarantee.** The 0.17.1 checkout is for learning in disposable local repositories. The [supported subset](../README.md#compatibility) describes what the implementation can do today. This draft asks a narrower question: **what should a future release have to keep working?** See the [release decision](readiness.md) for open checks.

For example, a fresh default repository, a tracked text file and a local save are **candidates**. Opening a SHA-256 repository and fetching from a local Git peer both work in specific experiments, but neither would be covered by that promise. A successful fetch says nothing about SSH support.

- **Candidate:** propose preserving the specified behavior and data across 1.x. A breaking change would require a migration and recovery plan before acceptance. This does not promise the same internal bytes, diagnostic text or performance.
- **Experimental:** implemented, with examples or tests, but not proposed as a stable interface or format. Work on copies. An opt-in experimental layout takes the repository outside the candidate scope. Metadata produced by an ordinary save does not.
- **Unsupported:** outside the current implementation's contract. Do not depend on a clean rejection of every possible input. **Deferred** means intentionally left for later design. **Unverified** describes missing evidence, not a claim that an operation is impossible.

## Recommended first guarantee

**Start with one local branch, two ways to choose bytes and one previous release.** This is a recommendation for [#77](https://github.com/smirror/cogit/issues/77), not an adopted policy. Only the intersection below would be in the first promise. The broader **candidate** lists on this page are options for later review. The [preservation tests](readiness.md#preservation-tests) are prerequisites, not results.

Use a fresh default `init` or a qualifying **0.16.0** copy. Require one writer, a complete linear history on the initial branch (or an unborn branch), format 0, SHA-1, loose objects, files refs and a full index. Include the intent entries, reflogs and operation records these commands create. Start with regular files, executable bits and distinct, portable UTF-8 names on local **case-sensitive ext4 on Linux** and **case-folding APFS on macOS**, subject to the [filesystem requirements](#platforms-and-data). The [rehearsal on both filesystems](readiness.md#linux-and-macos-results) tested the same implementation twice on each OS. It does not establish compatibility with a different candidate. A failure or missing run keeps the affected promise open.

| Proposed operation | What must survive | Why include it / evidence to check |
| --- | --- | --- |
| `init` in an empty directory; set and query local `user.name` and `user.email` | A usable default store and the requested identity, without changing unrelated settings | A reproducible start without Git or global settings. [Initialization](../tests/cli.rs) and [configuration](../tests/config.rs) cover collisions and invalid updates. |
| `track <file>` then `save "message"` with no path list or picks | Registration does not freeze bytes. Save the latest tracked content and modes, not untracked files. Retain the previous tip as parent after the first save. | The shortest local history workflow. [Tracking tests](../tests/tracking.rs) cover selection and refusals. |
| `pick <file>` on an existing tracked file, then `save "message"` or `commit` with a message | With a changed pick, record the picked bytes and keep later edits on disk. With only an unchanged pick, `save` takes the later edit; `commit` refuses because the index still matches HEAD. | Omitting this distinction risks saving the wrong version. Compare [selection](../src/stage.rs), [dispatch](../src/main.rs) and [regressions](../tests/pick_save.rs). |
| `status`, `log`, `rev-parse HEAD`, `check --full` | Distinguish staged and working changes, follow parents, report the saved ID and distinguish corruption from unreferenced objects. Do not change user data on inspection. | Users need to verify a save or restore. See [state checks](../tests/ux_guidance.rs) and [integrity checks](check.md). |

For these calls retain the [exit classes and output roles](#process-and-configuration), not exact prose. Require a safe way to [recover](recovery.md) an interrupted write without promising a stable journal format or a general undo interface.

**Hold back other candidates.** Path lists, mixed selections, staged deletions, multiple branches, switching, restore and merge add selection or overwrite cases outside these tests. Aliases, global configuration, extra inspection commands, other filesystems and non-portable names need their own evidence. This is a limit on the recommendation, not an instruction to remove existing behavior. Keep optional layouts, history editing, Git co-writing and local transfers experimental; they add other roots, writers or publication steps. Real networking is deferred. Windows worktrees and in-place format conversion remain unsupported, not just untested.

## Command boundaries

The unit of compatibility is an operation on a specified repository, not every flag of a command. The candidate below assumes a single writer, a complete default repository and ordinary files. Unlisted options and combinations carry no proposed guarantee. See the [dispatcher](../src/main.rs) and [command index](../README.md#find-a-feature).

| Scope | Current behavior proposed for preservation | Evidence and limits |
| --- | --- | --- |
| Candidate: start and inspect | `init` in the current directory; `config` for identity; `status` (`st`), `diff`, `log` (`history`), `show`, `context` and the no-argument overview for local work | [Discovery](repository.md#discovery-and-format-checks) uses the nearest `.cogit`, not `.git`. A broken inner repository is not an invitation to use an outer one. [Guidance tests](../tests/ux_guidance.rs) check state, not comprehension. |
| Candidate: choose bytes | `track`, `forget`, `save`, `pick` (`add`), `unpick`, `commit`. Registration is not a frozen snapshot. An ordinary save uses current tracked bytes; a path list narrows the save. `save` switches to index bytes when a non-intent entry is new or differs from HEAD. Picking an unchanged file alone does not freeze it. `commit` always uses the index. | [Existing picks](tracking.md#existing-picks) can leave later edits on disk. Do not mix picks with path-limited saves or new registrations. A staged deletion alone does not switch modes. Compare [tracking](../tests/tracking.rs) and [pick tests](../tests/pick_save.rs). |
| Candidate: navigate and protect files | Local `branch`, `switch`, `mv`, `rm`, single-file `restore` and fast-forward `merge`. Preserve refusal of obstructing untracked files and unreviewed local edits. | [Switch](../tests/branches.rs) and [file operations](../tests/file_ops.rs). A reviewed restore can overwrite a file; read the [restore rules](restore.md) first. No promise of atomic changes across multiple files. |
| Candidate: inspect the default store | `rev-parse` (`rev`) for HEAD and direct branch names, `ls-files` including `--stage`, `check` and `check --full`. Preserve object IDs and the distinction between corruption and unreferenced data. | [Integrity guide](check.md). Passing a check is not a backup, and a dangling blob alone is not a missing object. |

The following are **experimental** as a stability proposal, even where the exercises run today:

| Operations | Boundary and evidence |
| --- | --- |
| `amend`, `unsave`, `undo`, `redo`, `shelve`, `unshelve`, `recover` | [Local operation records](operations.md) and [interruption handling](recovery.md) are specific to CoGit. Preserve them during migration. Neither undo nor recovery restores arbitrary deleted data. |
| Non-fast-forward `merge`, `merge-base`, `resolve`, `cherry-pick`, `rebase`, `blame`, advanced diff and log options | [Merge and replay labs](lab-map.md) cover selected histories. Conflict state may need explicit continuation or abort. Not every Git strategy, rename or merge replay is supported. |
| `tag`, `reflog`, `pack-refs`, `symbolic-ref`, `update-ref`, `show-ref` | [Names and history](history.md) and [expiry](internals-expiry.md). Log positions can change. An old reflog entry is not a permanent restore point. |
| `hash-object` (`hash`), `cat-file` (`cat`), `ls-tree` (`ls`), `mktree`, `write-tree`, `commit-tree`, `update-index`, `sparse-checkout` | [Objects](objects.md) and [index lab](internals-index.md). Some plumbing writes even when used for inspection: `write-tree --stats` still writes trees. |
| `pack`, `verify-pack`, `multi-pack-index`, `commit-graph`, `gc`, `convert` | [Pack maintenance](internals-gc.md), [graphs](internals-graph.md) and [conversion](internals-convert.md). Preview is not reclamation; `gc --apply` can permanently delete objects. Conversion is not an upgrade. |
| `completions`, `ls-remote`, `clone`, `fetch`, `push` | [Bash and Zsh completion](cli.md) prints a script, not a stable shell API. Transfers are limited to [local peers](#git-and-local-transfer). |

## Process and configuration

**Candidate:** preserve the following exit classes for normal CLI execution, not termination by signals. Distinguish syntax errors from refusals after dispatch. The [CLI tests](../tests/cli.rs) exercise an unknown command and a missing repository. See the [entry point](../src/main.rs) for dispatch and output failures.

| Exit | What the caller can conclude | Example |
| --- | --- | --- |
| 0 | Success. The result goes to stdout and may be empty. Guidance can also appear on stderr. | Help or version, a successful save printing its ID, or a diff that found changes. |
| 1 | Operation or output error. Read stderr and inspect state before trying again. | Missing repository, missing local identity on lookup, or refusal to overwrite a modified file. |
| 2 | Argument parsing failed; read the usage diagnostic on stderr. | Unknown command or an invalid identity key. |

**A failed command is not a rollback receipt.** For instance, a save with an empty author override can write an unreferenced blob and tree before rejecting the identity, without moving HEAD. A merge can record conflicts; writing stdout can fail after publication. Check the exit status directly, not just whether stdout is empty. Preserve binary output as bytes. The proposed interface includes the compact status distinction between index and worktree and the save ID, not exact prose, ordering of help groups, color, completion internals or a general machine-readable schema. See [CLI compatibility](cli.md#compatibility).

**Identity:** the candidate keys are `user.name` and `user.email`. Local queries and `--list` select `.cogit/config`; `--global` selects `$HOME/.cogitconfig`, not Git's global config. A query does not compute the effective identity. For each author and committer name and email, the corresponding `GIT_AUTHOR_*` or `GIT_COMMITTER_*` field overrides local, then global settings. Empty overrides do not silently fall back. Duplicate keys read last but block edits. General Git configuration editing is unsupported. See [configuration](config.md), [implementation](../src/cmd/config.rs) and [tests](../tests/config.rs).

## Platforms and data

| Proposed boundary | Current implementation and limits |
| --- | --- |
| Candidate: local macOS and Linux worktrees | Regular files and executable bits, directories and the [documented path limits](../README.md#compatibility). macOS worktree names require UTF-8; Linux also accepts raw names. Resolve collisions before switching. Test both case-sensitive and case-folding storage; a platform name alone does not establish filesystem support. See [path handling](../src/work.rs) and [alias tests](../tests/checkout_alias.rs). |
| Required filesystem behavior | Local locks, same-volume hard links and the rename semantics required by each operation, including exclusive rename for worktree capture. Do not assume a network share, sync folder or removable volume provides these. See [object publication](../src/object/store.rs) and [worktree updates](../src/workspace.rs). Windows worktrees, tracked symlinks, submodules and Git filters are unsupported. |
| Candidate: ordinary default storage | Default `init`: format 0, SHA-1, files refs, loose objects, HEAD and local branches. Include the full index with v3 intent-to-add entries created by `track` and ordinary v2 entries after `save` ([tracking tests](../tests/tracking.rs)). Keep the [reflogs](../tests/refs_lab.rs), operation records and other metadata generated by these steps. Their presence does not exclude the repository or guarantee a stable editing interface. Preserve content, parents, names, selected versions and outstanding edits, not index stat data. |
| Experimental: alternate storage | [Format 1](../tests/repository_format.rs) with SHA-256, reftable or both; packed refs, explicit reflog editing, skip-worktree entries, index v4, split and sparse representations; self-contained v2 packs, MIDX v1 and single or split commit graphs. See the [format matrix](roadmap.md#choose-a-practice-repository), [repository checks](../src/repository.rs), [index reader](../src/index.rs) and [Git comparisons](testing.md). Presence of one supported feature does not establish all combinations. |
| Unsupported combinations | No simultaneous split and sparse-directory index, unknown mandatory index extensions, thin packs, signed commit headers, in-place hash conversion or ref-backend migration. Do not expect unknown optional index data to survive a rewrite. A hash change creates a **new** repository with new IDs; local settings and untracked files stay behind. |

## Git and local transfer

**Experimental interoperability.** Recent Git can inspect a supported store from the worktree root with `--git-dir=.cogit --work-tree=.`. The [shared-store test](../tests/interop.rs) alternates writers. Do not run competing writers: Git does not honor CoGit's workspace lock or protect all of its undo and shelf roots. Never use Git pruning as an upgrade step. Git integrity checks complement, not replace, CoGit checks.

All four transfer steps are **experimental**, not prerequisites for a stable local-only subset. Use only trusted, idle, self-contained local bare Git repositories. Installed Git services run over pipes; the peer can run hooks. Discovery lists HEAD and branches. Clone creates a new checkout of one branch. Fetch updates its tracking ref, not the current branch, index or worktree. Push offers the current saved tip to create or fast-forward a named branch. Check the peer before retrying a lost response. Exchange requires matching object formats and full history. See [the lab](internals-transfer.md), [transfer tests](../tests/local_transfer.rs) and [refusals](../tests/transfer_boundaries.rs).

**Unsupported:** untrusted peers, shallow or partial exchange, automatic integration, force push and deletion. **Deferred:** real network transports including SSH and HTTP. Local pipe tests are not network evidence.

## Upgrade evidence by source version

The destination here is the **0.16.0 source CLI** ([revision tested](https://github.com/smirror/cogit/commit/8ddbd0c894b065b931536c07081dd07c14e56026)), not a future 1.0 binary. For the first migration promise, test **only the latest published source, [0.16.0](https://github.com/smirror/cogit/releases/tag/v0.16.0)**, in the default subset above. This gives current learners a direct path without assuming transitive compatibility. Keep 0.15.0 as the first extension to consider because it has a pinned regression exercise. Keep running that exercise even before offering 0.15.0 support. The table records specific disposable fixtures, not support for every repository created by a tag. “Read” means inspecting a restored copy with the destination; “write” means changing that copy and verifying the result. No row establishes that an older reader can consume a rewritten store.

| Source | Read with 0.16.0 | Write with 0.16.0 | Return to the old version |
| --- | --- | --- | --- |
| 0.1.0, 0.1.1 | Unverified | Unverified | Keep matching binary and untouched backup; restoration unverified. |
| 0.2.0 | Unverified; see [safety fixes](../CHANGELOG.md#safety-fixes) before using the source CLI | Unverified. Do not attempt a partial index rebuild. | Protect the original. Do not repeat the affected restore, tag deletion or shelf operations with 0.2.0. A fix does not restore lost bytes. |
| 0.2.1 | Local smoke test: default SHA-1/files, one tracked file and one save; HEAD and file bytes matched | A second save on the copy retained the parent and passed `check --full` and Git `fsck --full` | The old CLI resolved the original tip on a fresh restore. No newer optional layouts tested. |
| 0.3.0 through 0.14.0 | Unverified per release | Unverified per release | Retain each matching backup and binary. [Feature milestones](roadmap.md#milestones) are not upgrade tests. |
| 0.15.0 | Default SHA-1/files, with a shelf in the lab and a separate one-file fixture | A new save on the one-file copy retained the old parent and bytes. The [upgrade exercise](../scripts/check_internals.py) checks index refresh and split, packed refs, GC, unshelve, undo, redo, `check --full` and Git `fsck --strict` | A fresh restore of the one-file backup opened with 0.15.0 at the original tip; the backup was unchanged. |
| 0.16.0 | Reference for the [preservation rehearsal](readiness.md#linux-and-macos-results), not a cross-version test | 0.16.0 workflows only | A new executable with the same version string is not proof of identical behavior. Record the revision. |

**What the next candidate must prove.** No row above establishes a read or write with a future build. For 0.16.0 require a cleanly closed source repository (pending edits and selected bytes are allowed, an interrupted update is not). Prove inspection without conversion first, then a verified save on a separate restored copy. That forward write, **without changing hash or ref backend**, is the proposed migration. Prove rollback independently from the untouched backup. See [P0 and P1](readiness.md#preservation-tests).

Hold 0.15.0 and 0.2.1 imports pending version-specific trials: even the successful old-CLI checks used fresh restores, never upgraded data. The 0.2.1 check compared the old tip and committed contents, not every restored worktree entry. For 0.1.x, 0.2.0 and each release from 0.3.0 to 0.14.0, forward migration and matching-version restoration both lack evidence here. **Reverse opening after a write is unverified and not proposed for any version**, including 0.16.0. Do not chain intermediate upgrades to bypass a missing test.

## Rehearse on a copy

1. **Stop writers.** Record the CLI versions, source revisions, object format, ref backend, HEAD, refs, index, outstanding edits and untracked files. Preserve the matching executable. Back up the **entire worktree including `.cogit`**: local settings, shared indexes, packs, operation records, shelves, locks and journals. Save any global configuration separately. Keep this backup untouched.
2. **Check the starting point.** Restore to a separate path. Compare contents and modes, check the tip and inspect the copy with the matching CLI. If an update was interrupted, follow [recovery](recovery.md) before considering an upgrade. Do not erase unfamiliar locks or rebuild a missing index from just the files you can see.
3. **Try the destination only on a copy.** Opening does not automatically convert formats. Compare status, staged entries, refs, saved bytes and history before writing. Exercise a representative write on the trial copy; check the old parent, new contents and remaining edits. Run the [integrity checks](recovery.md#verify-the-result), including `check --full`. A missing object, unexplained change or incompatible format blocks the proposed guarantee. Keep the failed copy for diagnosis.
4. **Return by restoration, not downgrade.** Stop writers, preserve any newer work separately and restore the untouched backup to another empty location. Open that restore with its matching CLI and verify the original state. This returns to the backup point, **not** to edits made after it. Reinstalling a binary cannot undo an on-disk change. Never point the old CLI at the only upgraded copy.

For a disposable rehearsal, use the [pinned baseline exercise](readiness.md#reproduce-the-local-checks). The lab deliberately enables optional formats on a test copy; it is not a recommendation to run maintenance during migration. The [release checklist](readiness.md#evidence-required-before-a-stable-release) still needs platform evidence, failure testing and participant results. A passing rehearsal is not a release decision.
