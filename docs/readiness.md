# What is ready after 0.15.0?

**Decision: hold v1.0.0.** [0.16.0](https://github.com/smirror/cogit/releases/tag/v0.16.0) was published for local learning and experiments in disposable repositories. Passing the exercises demonstrates the listed behavior, not ease of use, general Git compatibility or production durability. The [draft compatibility contract](compatibility.md) proposes a default local subset, not a guarantee for every command that runs today.

## Roadmap checkpoints

| Work | Evidence in this checkout | Decision and next check |
| --- | --- | --- |
| [#75](https://github.com/smirror/cogit/issues/75) N0–N1 | [Scope and protocol](internals-transfer.md), [framing](../src/transport/packet.rs), [discovery comparison](../tests/transfer_boundaries.rs) | Experimental. A local Git service over pipes, not a Git network client. Test unborn HEAD, malformed records and the exact default name. |
| N2–N3 | [Fetch, checkout and GC](../tests/local_transfer.rs), [no-replace staging](../src/staging_dir.rs), [quarantine](../src/pack/wire.rs) | Experimental. Local files and reftable checkouts tested with SHA-1 and SHA-256. Include a damaged stream, late ref writer, ambiguous tracking names and present/late destinations. |
| N4–N5 | [Single-branch push](../src/transport/push.rs), [response and storage faults](../scripts/lab_transfer.py), [reconciliation exercise](internals-transfer.md#capstone-create-edit-rescue-reconcile) | Creation and fast-forward only. Test rejection, alias protection, explicit integration, lost confirmation and exclusion of unrelated objects. Defer real networking, including SSH, to a separate design. |
| [#76](https://github.com/smirror/cogit/issues/76) U1–U3 | [Guidance](../tests/ux_guidance.rs) and [before/after exercises](usability.md#automated-comparison-not-a-participant-study) | Retain compact `status`, explicit staging, exit codes and local save semantics. The overview and `context` are human-readable, not a stable machine format. |
| U4 | [Facilitator script, scoring and blank sheet](usability.md) | **Open.** No participants or human measurements. Obtain informed consent, compare matched tasks, investigate mistakes and repeat affected tasks before making usability claims. |
| [#77](https://github.com/smirror/cogit/issues/77) E1–E3 | [Curriculum map](curriculum.md), [learning path](course.md), [lab runner](../scripts/check_internals.py), [Git comparison tests](testing.md) | Introductory exercise and 18 implementation labs including the transfer capstone. Assess student understanding separately. |

## First scope decision

For [#77](https://github.com/smirror/cogit/issues/77), review the [minimum local workflow](compatibility.md#recommended-first-guarantee) before the wider candidate list. Recommend one default SHA-1/files branch, local identity, ordinary and picked saves, and the inspections needed to verify them. Test a fresh store and direct migration from **0.16.0** on both named filesystems. Keep the [0.15.0 lab and earlier evidence](compatibility.md#upgrade-evidence-by-source-version) as regression evidence, not additional promises. No proposed downgrade, shared-writer or transport guarantee. The broader quality checks and U4 remain separate from this decision.

## Evidence required before a stable release

- **Compatibility:** compare the [proposed boundary and upgrade evidence](compatibility.md#upgrade-evidence-by-source-version) with the [supported subset](../README.md#compatibility), [configuration](config.md), [commands](cli.md) and [repository layout](repository.md). Keep the existing `track` / `save` and `pick` / `commit` workflows distinct. No automatic format changes on open. The new commands are experimental and need not block a stable local-only subset if explicitly excluded. No Tabula Rasa dependency.
- **Data:** stop writers and back up the entire worktree including `.cogit`. Restore **a separate copy**, open it with the candidate, run `cogit check --full`, inspect representative files, refs and operation history and follow [recovery](recovery.md) if interrupted. The upgrade exercise checks a restored copy made by an earlier CLI. Never assume reinstalling that CLI downgrades new on-disk data. Preserve the original and its matching executable. Never run Git pruning on a CoGit store.
- **Failures:** rerun the interrupted-write, mutation, corrupt-object, unsupported-format, ref-lock and transfer-fault tests. The checkout lab limits one process's file size and checks a failed write and successful retry. This is not a physical disk-full or power-loss test. A separate [#77](https://github.com/smirror/cogit/issues/77) trial on a bounded macOS HFS+ image reproduced `ENOSPC` during `save`; retrying on a restored copy matched the control. This single case does not cover failure during ref publication, after journaling or on other filesystems. Unresolved data loss or incompatible changes are release blockers.
- **Platforms:** require the [Linux and macOS checks](../.github/workflows/rust.yml), including case-sensitive and folding filesystems, plus the separate course job. Record OS, versions, exact source revision, failures and skips in [the release assessment](https://github.com/smirror/cogit/issues/77). A previous tag's CI is not evidence for this build.
- **Publication:** require an agreed compatibility policy, reviewed candidate commit, [license](../LICENSE), [change notes](../CHANGELOG.md), reproducible tests, upgrade guidance and an explicit release decision. No release authorization, remote CI result or public tag for this candidate is implied by this checklist.

## Local rehearsal on 0.16.0 sources

**Earlier macOS results, not a pass for a future candidate.** On macOS 27.3.1 arm64 with Git 2.54.0, a case-folding APFS scratch directory passed hard-link, locking, replacement and exclusive-rename probes. Separate offline debug builds of [rehearsal revision 288f7ea](https://github.com/smirror/cogit/commit/288f7eaa1c0a84a3253e1edf3e2a2f031fb64b7d) and [the 0.16.0 tag](https://github.com/smirror/cogit/commit/1434e0620be8e63314b8726bd85cb68b31105b4c) with Rust 1.101.0 produced **identical binaries**. The restored-copy trials check the procedure, not cross-version compatibility.

| Part of the [plan](#preservation-tests) | Observed on disposable default SHA-1/files stores |
| --- | --- |
| Save selection and return | Six variants per producer used separate read, write and return copies. Ten writes preserved the parent and selected bytes. Both unchanged-pick `commit` attempts correctly refused with exit 1, leaving the later edit intact. The producer reopened only its own pristine restore. |
| Refusal and lost output | Checked 56 lock or damaged-data cases across both producers, plus an initialization collision. The [prepared Git writer](../scripts/check_save_interop.py) blocked both path-limited and ordinary saves in separate trials; retry used Git's new tip. In eight closed-pipe cases the save reported failure **after** publication. Inspection matched the successful control; no second save was needed. |
| Interruption | On instrumented copies of `288f7ea`, 56 child-process kills covered journal, changed index, branch and cursor writes where applicable. Separate recovery copies retained later edits. Eight further kills bracketed local identity replacement. Two interrupted initializations were preserved for comparison while initialization and a first save succeeded in new directories. |

## Linux and macOS results

**All 145 Linux/ext4 cases met their expectations.** The comparison used the earlier APFS records above, not a new macOS run. The eight groups were 12 save/restore cases, 56 lock or corruption cases, one initialization collision, two conflicts with a prepared Git writer, eight closed pipes, 56 journal interruptions, eight identity interruptions and two initialization interruptions. In all eight pipe cases `save` exited 1 after publication. Inspect history before retrying.

- **135 cases matched on the recorded comparison fields**, not necessarily every byte on disk.
- **10 successful writes matched semantically:** saved and indexed bytes and pending edits agreed, but the SHA-256 of `.cogit/index` differed after Git inspection. In a separate Linux replay, `git diff --name-only` changed only the index stat cache and checksum. The original APFS index files were unavailable, so the cause there is unknown. The environments differed by more than filesystem.

**Rehearsal setup.** Alpine 3.24.4 (Linux 6.18.15 aarch64, Git 2.54.1, Rust/Cargo 1.96.1) used guest-local, case-sensitive ext4, not a shared or overlay mount. Locking, hard-link, replacement and exclusive-rename probes passed. Both revisions above were built separately in debug mode with `cargo build --locked --offline -j1`. Product sources and dependencies were the same; the two ordinary binaries were identical **within each OS**. Only disposable builds injected process kills; recovery used ordinary binaries. The [protocol below](#preservation-tests) describes what to repeat; the [local checks](#reproduce-the-local-checks) do not replay this matrix.

**Failed attempts and reruns.** Alpine 3.23 with Rust 1.91.1 could not compile `array_windows`; the newer toolchain required no product change. The first supplementary Linux inspection failed when the index changed. The rerun gave Git diff commands byte-identical index copies via `GIT_INDEX_FILE` and retained the full before/after comparison. Seven Linux rechecks strengthened five refusal snapshots and two first-save checks after interrupted initialization. Neither failed attempt counted as a pass; rechecks added no cases or macOS observations.

**Stable release remains on hold.** This tested restoration, not cross-version migration, downgrade or power loss. No guarantee changes. Complete P0 and P1 with a distinct pinned candidate on both filesystems, including direct migration from 0.16.0 and real `ENOSPC` at the planned points. The [release checks](#evidence-required-before-a-stable-release) still apply; U4 participant testing remains separate and open.

## Preservation tests

**Required tests for the candidate.** Run P0 first, then P1. Both are required before adopting the [first guarantee](compatibility.md#recommended-first-guarantee). A missing environment, unobserved failure point or skipped check is an open item, not a pass. Stop on unexplained data loss or incompatible changes, including those found outside the proposed subset. Keep the failing copies and reproduction steps; fix and repeat affected cases before reconsidering scope.

### Common setup and record

- Pin the proposed binary **C** by revision and digest. Run each row on both Linux/ext4 (case-sensitive) and macOS/APFS (case-folding). Measure actual case behavior, locking, same-volume hard links and rename behavior on a scratch directory first. Use a private home and synthetic identities, no inherited overrides, no live repositories. For space tests use only a bounded disposable filesystem, never fill the host.
- Start with empty directories for setup tests. Otherwise use a default repository with two saves, an executable, an edited tracked file and an untracked sentinel. Make independent variants: a new registration edited after `track`; a changed pick A edited again to B; an unchanged pick followed by B. Do not combine registrations and picks. Keep a no-fault control for each variant.
- Before each trial stop writers and [back up the complete tree](compatibility.md#rehearse-on-a-copy). Run on a restored copy. Compare file bytes and modes, config, refs, HEAD and parents, index entries and flags, saved content, reflogs and operation history with the recorded starting state and control. Verify the original and backup have not changed. Never discard a later edit to make the comparison pass.
- **For every failure**, preserve the failed state before repair. Inspect a second copy with enough space. Follow the [lock and journal rules](recovery.md#before-you-write-anything); use `recover` only for a recognized interrupted update. A recognized, unambiguous journal **must recover successfully**. On ambiguity or corruption, stop and demonstrate restoration elsewhere with the backup and matching CLI. That fallback counts only for deliberate corruption cases, never as a substitute for required recovery. Check healthy results with `status`, `check --full` and independent inspection of saved bytes and parents. Retry only a confirmed unpublished operation; verify exactly one intended result, not just exit 0.
- **Record one result per row, variant, platform and failure point** in the candidate's #77 assessment: builds, OS/filesystem and options, commands, trigger and observed phase, exit and both streams, before/after manifests, preserved-copy location, recovery and retry outcome, expected versus actual state, pass/fail/open and reason. Distinguish simulated faults from actual `ENOSPC`; keep failed attempts alongside reruns. Use synthetic data and redact private paths.

### P0 — Native writes and recovery

**What to repeat and why.** [#77](https://github.com/smirror/cogit/issues/77) records two different checks at the [0.16.0 integration](https://github.com/smirror/cogit/commit/1434e0620be8e63314b8726bd85cb68b31105b4c). Neither establishes the result for C on the two specified filesystems.

- **Row 2 — real lock contention.** The [Git interop script](../scripts/check_save_interop.py) used a prepared `git update-ref` transaction to hold the current branch lock. A path-limited save refused; HEAD, lock, index and local bytes stayed intact, with no recovery journal. After Git committed, an explicit retry saved those bytes on the new parent. Repeat this regression with C and add a **no-path** variant for the proposed workflow on each filesystem. Compare the stopped copies before retry and check the parent and contents afterward. This tests refusal, not support for concurrent writers.
- **Row 3 — process death.** The local instrumented build recovered after `SIGKILL` immediately following journal, index and ref writes. Repeat those reachable cuts with a separately identified instrumented build from C's revision on both filesystems. Add the cursor boundary and explicitly test index-only operations and later edits. Record which cut each run actually reached. These were not power cuts, allocation failures or evidence for row 4.

| Test on C | Trigger and existing evidence | Required observation on the trial and recovery copies |
| --- | --- | --- |
| 1. Establish the control | Run the minimum workflow without faults. Repeat initialization with a colliding entry and local identity updates with a held [config lock](../src/cmd/config.rs). | No overwrite or stolen lock. Compare identity, exit classes, staged versus working status and saved ID. Registration takes the latest bytes; changed picks save A while B stays on disk. An unchanged pick alone does not freeze A for `save`. On a separate copy `commit` must exit 1 with HEAD, index, history and B unchanged. Neither the no-op pick nor that refusal should publish an operation. |
| 2. Refuse unsafe inputs | In separate copies hold the index or branch lock, damage the index checksum, remove a referenced object or corrupt its bytes. Exercise the relevant reader and writer. Compare [tracking refusals](../tests/tracking.rs) and [object checks](../tests/incremental.rs). | A conflicting writer must refuse without moving the tip or replacing the index. Require detection when reading affected data, not detection of every unrelated defect by every command. Preserve locks, edits and evidence of corruption. Restore from the intact copy, never reconstruct the index from visible files. |
| 3. Interrupt publication | Interrupt `track`, `pick`, `save` and `commit` at applicable [publication steps](../src/workspace/operations.rs): after journal persistence, after a changed index, after branch publication and after cursor publication before cleanup. Include first and subsequent saves. [Simulated recovery](../src/workspace.rs) alone does not cover all these cuts. | On the recovery copy edit the selected file again before `recover`. An unmoved branch requires the old index for a save; a published tip requires the matching new index and parent (none on first save). For index-only changes use the operation cursor, not HEAD. Require coherent history, preserved edits, no duplicate operation and no pending journal. Compare retries with a control given the **same later edit**: ordinary `save` and `pick` take current bytes; a save with a changed pick still records A. |
| 4. Exhaust space and lose confirmation | Repeat applicable writes with real space exhaustion during object or journal creation, index replacement, ref publication and cursor update. Record the failing write, sync or rename. Separately force stdout failure after publishing a save. The HFS+ case above and a process file-size limit do not cover these points. | Before publication protect the old state; after publication verify the committed state as in row 3, even on exit 1. Account for unreferenced objects separately. A missing reachable object, mixed state, silent overwrite or a second save on recovery fails the test. |
| 5. Protect setup and identity | Interrupt initialization during metadata creation and repeat with space exhausted. For each local identity key interrupt the [config write](../src/cmd/config.rs) before and after replacement; exhaust space during write or sync. | For incomplete initialization preserve the failed directory and retry in a fresh empty one; no false success or damage outside the new store. Config has its own lock, not a worktree journal. Require the complete old value before rename and the complete new one after, with permissions and unrelated settings intact. Verify the effective identity in the next saved commit. |

### P1 — Direct migration and return

Use independently built [0.16.0](https://github.com/smirror/cogit/releases/tag/v0.16.0) as producer on each platform. Repeat the common variants. Keep three sets of independent restores per backup:

1. **Read:** inspect with C, including history and index flags. Verify no conversion or change to saved IDs, selected content, settings or worktree.
2. **Write:** on independent restores repeat P0 except initialization, including local config replacement, save and commit, interruptions and space failures. Compare old history, new parent, saved bytes and outstanding edits. Check that restoration and retry still meet P0 on an imported store.
3. **Return:** set newer work aside. Open only the third, untouched restore with the producer. Require the original manifest, history and pending changes at backup time. This tests rollback by restoration, not reading C's output with 0.16.0.

### Before extending the promise

Keep the same records, controls and recovery rules. A missing result here blocks the corresponding extension, not by itself the smaller proposal.

- **Older sources:** repeat P1 first with 0.15.0, then with each additional tag actually proposed. The [historical smoke tests](compatibility.md#upgrade-evidence-by-source-version) cannot substitute. Respect the 0.2.0 safety warning. A reverse-read claim would need a separate disposable clone of C's successful write and comparison with the **new** manifest, not the backup.
- **More layouts or filesystems:** vary one dimension at a time on C, then each proposed combination and producer. Repeat P0/P1 across index and ref publication; include all shared index, pack and shelf dependencies in the manifest. Check restored roots and content, not just the current branch. Refuse unexpected conversion.
- **More file operations:** use the separate cases below. Keep Git co-writing and transfer outside this matrix; they need a separate peer and concurrency design.

#### File operation extensions

On C on both filesystems, start each refusal, clean control and interruption from its own copy. Refusals must preserve HEAD, index, worktree bytes and modes, with no new operation. For interruptions inspect a **second copy** under the [worktree rules](recovery.md#run-recovery). Preserve and move aside any occupied [capture slot](recovery.md#before-you-write-anything) before recovery. If rollback encounters an unexpected file, even planned output, require a safe stop; review and move it aside before retrying recovery. Never delete it to force a pass.

| Operation | Refusal and control fixtures | Reachable cuts and required recovered state |
| --- | --- | --- |
| [Path-limited save](../src/workspace.rs) | With a changed pick, refuse a path list. Separately refuse an ordinary save mixing a changed pick and a new registration. For success edit two tracked files without picks and save one by name. | No worktree capture. Interrupt after the changed index but before branch publication, then separately after branch publication before the cursor. Require the old tip and index in the first case; in the second, one child recording only the named edit and its matching index. Both worktree edits survive; the other stays pending. |
| [Branch switch](../tests/branches.rs) | Use an existing target branch that replaces a tracked file and adds a new path. Refuse separately with a local edit to the replaced file or an untracked obstruction at the new path. For success start clean with neither obstruction. | Interrupt immediately after capturing the replaced file, after index replacement before HEAD switches, and after the HEAD switch before cursor publication. Before the switch restore the original branch, index and files; afterward retain the target checkout and finish the cursor. Verify unrelated files throughout. |
| [Single-file restore](restore.md) | Modify an indexed file. Refuse plain `restore` and a stale `--expect`. For success back up the edit and supply its reviewed current blob ID to replace it with the indexed version. | HEAD and index stay fixed; there is **no ref publication**. Interrupt just after capture and separately after cursor publication before journal removal. Before the cursor, restore the recorded preimage and mode; after it, keep the indexed bytes and mode. Check the saved edit separately. |

## Reproduce the local checks

Use a matching clean source copy with a saved 0.15.0 binary at `$OLD`, outside the build directory. The feature check compares versions, not published tags. The ignored graph measurement runs separately in the graph chapter. Run the transfer exercises only with a trusted Git installation; they never need a remote account.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
cargo build --release --locked
python3 scripts/check_version.py --feature-from v0.15.0 --binary target/release/cogit
python3 scripts/check_readme.py
python3 scripts/check_internals.py --baseline "$OLD"
python3 scripts/check_save_interop.py target/release/cogit
python3 scripts/check_tasks.py "$OLD"
python3 scripts/check_tasks.py target/release/cogit
```

A successful refusal is evidence only if the protected state is also inspected. Record failed runs alongside the fixes and reruns. Do not replace missing participant or platform measurements with a scripted pass.
