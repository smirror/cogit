# Which objects can a collector forget?

[Implementation labs](internals.md) · [Pack format](internals-pack.md) · [Ref storage](internals-refs.md) · [Undo and shelves](operations.md)

A shelf can be the only copy of an edit. It is not in a commit, the current index or the working file. A collector that gets its roots wrong can pass `git fsck` and still make `cogit unshelve` lose data.

**This is a disposable-repository lab, not a maintenance recommendation.** `cogit gc` is a read-only preview. Only `cogit gc --apply` replaces the object directory. Apply makes a fresh plan; the preview does not reserve objects. There is no grace period: a blob just written with `hash-object -w` or a standalone `mktree` result may disappear immediately. Do not try this on valuable data or while another program uses the repository.

## Three definitions of live

* **Naive:** walk from `HEAD`, following commit parents and trees, as in the [basic object walk](../src/cmd/check.rs). Delete everything else. Even an unmerged branch or a picked but unsaved blob breaks this rule. Deleting a pack because *one* member is dead also discards its live neighbors. Keeping just the selected compressed entries can omit their delta bases.
* **Git:** [reachable.c](https://github.com/git/git/blob/master/reachable.c) walks from refs, indexes and other Git roots, including reflogs when requested. [Git GC](https://git-scm.com/docs/git-gc) coordinates multiple maintenance jobs, including [repacking](https://git-scm.com/docs/git-repack), expiration and possibly cruft packs. Git normally protects recent loose objects against concurrent creation. `git fsck --unreachable` is a useful independent observation, **not** a list of objects safe for cogit to delete. Git knows nothing about the operation cursor.
* **Cogit:** [mark](../src/gc.rs) verifies every loose object and every packed copy, checks edge types even for garbage, then walks an explicit stack with a visited set. It keeps **every commit and annotated tag**, even without a current name, plus all of their descendants in the object graph. It also starts from the roots below. Only unmarked trees and blobs qualify. There is no reflog, backup or operation expiry.

[Root collection](../src/gc/roots.rs) covers detached or symbolic HEAD, every ref namespace including `refs/cogit/backup/`, packed entries even when shadowed by loose files, verified tag peeling, and both nonzero endpoints of every reflog entry, including deleted names. It reads index stages, split overlays and standalone shared bases, intent and skipped entries, and valid cache-tree IDs. An unknown optional extension such as `REUC` stops GC rather than silently hiding an ID. The optional commit-graph is verified against the retained commits, not used as evidence of reachability. Valid Git `ORIG_HEAD` and `FETCH_HEAD` IDs are roots too. Regular hook files are inventoried, never run by GC. Unsafe links and unsupported metadata still stop collection.

[Operation roots](../src/workspace/gc_roots.rs) use the actual [replay codec](../src/workspace/operations.rs). Check the cursor checksum, operation filenames and checksums, exact re-encoding, action names, shelf consumption and both stacks. Follow both ref maps and tip records and **all four snapshots** (old/new index and from/to worktree), including operations no longer on either stack. This preserves e.g. a dirty preimage captured by `restore`. A pending `worktree-recovery`, `merge-state`, `replay-state` or `sparse-transition` blocks collection altogether. No journal is expired or partially interpreted. Completed merge, cherry-pick and rebase records are retained for undo and redo.

## Why publication is a separate step

1. [CLI dispatch](../src/main.rs) holds a shared advisory `flock` on the existing `objects` directory for object-using commands, including plumbing and the phase of an explicit-path save that releases the workspace guard. GC takes it exclusively, then takes the [workspace guard](../src/workspace.rs). Locks are nonblocking and create no files. Direct library writers must take `gc::shared_guard` for the whole operation too.
2. [Inventory](../src/gc/inventory.rs) admits only known paths under `.cogit`. It records device, inode, mode, size, change time and content digest of files. Links, special files, locks, unknown records, malformed or incomplete pairs and missing required objects stop collection. Recheck after marking. Preview ends here; it lists full candidate IDs and current object bytes, not a prediction of compressed savings.
3. [Apply](../src/gc/publish.rs) copies the store into a private `gc-*` directory inside `.cogit`, never hard-linking a live object. [Rust `pack::repack`](../src/pack.rs) resolves even omitted delta bases and builds a self-contained pair. Discard duplicate copies **in staging**, then verify the isolated packed ID set equals the marked set. An empty set needs no pack. Sync the replacement and hold its exclusive lock as well.
4. Recheck both manifests just before a single atomic **directory exchange**. A failure before exchange leaves the active store unchanged. An interruption after exchange leaves a complete new store, never half of a pack/index pair. Sync the parents and verify that only the two stores traded places before retiring exactly the inventoried original files. Unexpected changes stop retirement. A leftover `.cogit/gc-*` blocks another collection: preserve both directories for inspection, never blindly delete or promote the residue. [Boundary tests](../src/gc/publish.rs) simulate late writers, incomplete output and interruption before old-file retirement.

This is Linux/macOS-style `RENAME_EXCHANGE`/`RENAME_SWAP`; unsupported filesystems fail rather than falling back to two renames. Advisory locks cannot exclude native Git or arbitrary filesystem writers. Rescanning detects observed changes, not all possible races with an active or malicious process. Quiescence is a precondition. The interruption tests cover process stops, not arbitrary hardware failures. No alternates, linked worktrees, shallow boundaries, unknown sidecars, nested shared indexes or unsupported index layouts are inferred. A file over 256 MiB is refused; [pack limits](internals-pack.md#limits-and-cost) also apply.

## Run in isolation

From the source root, with Rust, Git and Python 3:

```sh
cargo test --locked --lib gc::
cargo test --locked --test gc -- --nocapture
cargo build --release --locked
python3 -B scripts/lab_gc.py target/release/cogit
```

The [lab](../scripts/lab_gc.py) makes a temporary HOME and worktrees and removes them on exit. It saves `a`, shelves a private edit, writes an unreferenced 65,536-byte deterministic blob, packs without pruning, and uses fresh copies for each iteration. It runs `git fsck --unreachable`, `cogit gc`, then `cogit gc --apply`, checks Git can still read the shelf but not the discarded ID, and actually unshelves the bytes. Git is a test oracle only; the collector runs no external commands.

### One measured run

macOS arm64, release build. Median of three samples after one warm-up per command; each is a new process. `wait4` reports user + system CPU and peak RSS. These jobs do **different** work; this tiny experiment compares policies and costs, not general speed.

| Command | Wall ms | CPU ms | Peak RSS MiB | Object bytes left |
| --- | ---: | ---: | ---: | ---: |
| `git fsck --unreachable` | 57.28 | 33.95 | 7.00 | 132,836 |
| `cogit gc` | 8.17 | 5.40 | 4.17 | 132,836 |
| `cogit gc --apply` | 42.80 | 14.04 | 4.66 | 1,446 |

The original six loose files occupied 65,802 bytes. Adding a pack left six loose **and** six packed copies. Git flagged the shelf as unreachable; cogit selected only the injected blob. After exchange `git count-objects -v` reported zero loose and five packed objects in one pack. Net reduction: **131,390 bytes**, counting file lengths including the `.idx`, not allocated blocks or just the dead payload. Repacking small inputs can instead increase size. The OS block counters were zero, not evidence of no I/O. Local run log: `target/internals/gc-lab.jsonl`.

The [integration tests](../tests/gc.rs) also start with garbage present **only inside a pack** and another loose candidate. Git reported five unreachable blobs; cogit removed two and kept the empty registration, shelf and redo-only bytes. The store shrank from 42,540 to 1,500 bytes. The tests compare canonical object bytes and exercise `fsck --strict`, undo, redo, unshelve, packed shadows, backups, split/sparse state and paused versus completed replay.

## Cost model

For V distinct objects and E typed links, graph validation and marking cost O((V + E) log V) with ordered maps/sets after decoding. Memory includes O(V + E) graph storage, path manifests, operation metadata, the largest decoded object, and pack reader/writer buffers. This is not a streaming collector. Marking loads each pack once and decodes every entry from it. Other reads of packed-only objects, such as root lookups, [reuse a pack within the command](internals-pack.md#limits-and-cost) while its files are unchanged. If the packs in use exceed the cache limit, Q lookups into a P-byte, N-entry pack can still cost O(QP) bytes and O(QN log N) offset work, aside from inflation. Ref lookups open `packed-refs` every time, but reparse it only after the file changes.

Inventory hashes all known files more than once. Apply also copies the original object store, writes and syncs a replacement and re-reads it independently. Allow extra space for a full store copy **plus** the new pack and index. Those costs buy an isolated verification step and a single publication boundary, not a scalable implementation for large repositories.
