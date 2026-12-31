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

## Evidence required before a stable release

- **Compatibility:** compare the [proposed boundary and upgrade evidence](compatibility.md#upgrade-evidence-by-source-version) with the [supported subset](../README.md#compatibility), [configuration](config.md), [commands](cli.md) and [repository layout](repository.md). Keep the existing `track` / `save` and `pick` / `commit` workflows distinct. No automatic format changes on open. The new commands are experimental and need not block a stable local-only subset if explicitly excluded. No Tabula Rasa dependency.
- **Data:** stop writers and back up the entire worktree including `.cogit`. Restore **a separate copy**, open it with the candidate, run `cogit check --full`, inspect representative files, refs and operation history and follow [recovery](recovery.md) if interrupted. The upgrade exercise checks a restored copy made by an earlier CLI. Never assume reinstalling that CLI downgrades new on-disk data. Preserve the original and its matching executable. Never run Git pruning on a CoGit store.
- **Failures:** rerun the interrupted-write, mutation, corrupt-object, unsupported-format, ref-lock and transfer-fault tests. The checkout lab limits one process's file size and checks a failed write and successful retry. This is not a physical disk-full or power-loss test. A separate [#77](https://github.com/smirror/cogit/issues/77) trial on a bounded macOS HFS+ image reproduced `ENOSPC` during `save`; retrying on a restored copy matched the control. This single case does not cover failure during ref publication, after journaling or on other filesystems. Unresolved data loss or incompatible changes are release blockers.
- **Platforms:** require the [Linux and macOS checks](../.github/workflows/rust.yml), including case-sensitive and folding filesystems, plus the separate course job. Record OS, versions, exact source revision, failures and skips in [the release assessment](https://github.com/smirror/cogit/issues/77). A previous tag's CI is not evidence for this build.
- **Publication:** require an agreed compatibility policy, reviewed candidate commit, [license](../LICENSE), [change notes](../CHANGELOG.md), reproducible tests, upgrade guidance and an explicit release decision. No release authorization, remote CI result or public tag for this candidate is implied by this checklist.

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
