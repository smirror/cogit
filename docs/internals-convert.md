# Convert a repository without changing the original

`cogit convert --object-format=sha256 ../wide` builds a separate working copy of a clean SHA-1 repository. Use `--object-format=sha1` to go the other way. The destination must **not exist**. Its parent must already exist, outside the source. Run on an idle filesystem with space for a second checkout and **unpacked** objects. Stop all other tools first. Keep a complete backup; this is not a replacement for one.

## Round trip

Start in a fresh empty directory with a configured identity and Git with reftable and `git refs verify` support. All three directories below are disposable. The expiry command only previews changes; `gc --apply` really replaces the object store.

```sh
mkdir original
cd original
cogit init --ref-format=reftable
printf 'one\n' >a
cogit track a
one=$(cogit save one)
printf 'two\n' >a
two=$(cogit save two)
cogit tag -a sample -m example
printf 'private\n' >a
cogit shelve
cogit pack
cogit multi-pack-index write
cogit convert --object-format=sha256 ../wide
test "$(cogit rev-parse HEAD)" = "$two"
cd ../wide
g() { git --git-dir=.cogit --work-tree=. "$@"; }
test "$(g rev-parse --show-object-format)" = sha256
test "$(g rev-parse --show-ref-format)" = reftable
test "$(g rev-parse 'sample^{}')" = "$(cogit rev-parse HEAD)"
test "$(g rev-parse 'HEAD^')" = "$(cogit rev-parse 'HEAD@{1}')"
g refs verify
g fsck --strict
cogit reflog expire HEAD --expire=0 --dry-run
cogit gc --apply
cogit convert --object-format=sha1 ../roundtrip
cd ../roundtrip
test "$(g rev-parse HEAD)" = "$two"
test "$(g rev-parse 'HEAD^')" = "$one"
cogit unshelve
test "$(cat a)" = private
cogit undo
cmp a ../original/a
cogit check --full
g fsck --strict
```

## Which bytes change?

Merely editing `extensions.objectFormat` makes the reader expect the wrong widths. Searching and replacing hex strings also corrupts ordinary messages and filenames. Git's [hash transition design](https://git-scm.com/docs/hash-function-transition) distinguishes object names from object contents. This command converts a closed snapshot, not a live dual-hash mapping.

1. [Inspect the source](../src/gc.rs) under the same guards as GC. Verify the complete object graph, including unreachable objects. Refuse conflicts, incomplete recovery, skipped paths, a dirty tracked checkout or a staged change. A clean split or v4 index is read logically. Never prune during conversion.
2. [Translate objects](../src/convert/objects.rs) from leaves to roots. Blob bodies stay identical. Rewrite raw tree IDs, commit tree and ordered parent headers, then tag targets. Preserve literal ID-looking text in paths and messages. All source objects, **even unreferenced ones**, are included. The output can therefore contain historical secrets and be much larger than a pack.
3. [Translate files refs and logs](../src/refs/convert.rs) or [the live reftable snapshot](../src/refs/reftable/convert.rs) without switching backend. Reorder packed names if a backup ref changed spelling. Keep log identities, timestamps and messages; retarget both endpoints. [Rewrite immutable operations](../src/workspace/operations/convert.rs) before their cursor, including the dependency from an unshelve to its shelf. The converted repository uses loose objects and a standalone v2 index. Rebuild optional packs, MIDX and commit graphs there if needed. Git's `ORIG_HEAD` and `FETCH_HEAD` IDs are translated, but executable hooks, local settings and commit-message scratch files are not copied. Staging stays private. The published directory follows the creation mask; set `umask 077` in a subshell before conversion if only the owner should have access.
4. [Validate and publish](../src/convert.rs) using a private directory next to the destination. Check the rebuilt store, refs, journals, index and checkout; sync files and directories, recheck the source, then rename without replacement. A late arrival must not be overwritten. On interruption, preserve the source and inspect any `.cogit-convert-*` directory. After a directory-sync failure the destination might already be visible. Verify it before using it. Roll back by returning to the unchanged source, not by changing configuration.

For V objects, E dependency edges and B decoded bytes, the graph sort is O(V + E); ordered ID lookups add O((V + E) log V). Translation stores IDs and edges, not all payloads, with additional memory for the current objects, checkout index, reference snapshots and operation map. Verification and conversion make multiple passes. Packed reads can repeatedly load a pack and reconstruct deltas, so disk traffic can greatly exceed B. A loose destination trades compression sharing for simple verification.

## Limits

- The source must be a supported local `.cogit` layout. The closed [maintenance inventory](internals-gc.md) deliberately rejects foreign metadata such as reverse-index `.rev` files, locks and unlisted tables. Do not delete unfamiliar files to force conversion.
- No in-place update, overlay of an existing directory, cross-format fetch, signed objects, notes or replacement refs. Unsupported headers, malformed input and missing dependencies stop publication. Converting to SHA-1 is for compatibility; it does not add a security guarantee.
- Untracked and ignored files, local identity, configuration and `info/exclude` are **not copied**. They remain in the original. Review settings and restore the desired ones separately. Earlier binaries cannot necessarily open the destination.

From the source root run `cargo test --locked --test convert_objects --test convert_refs --test convert_operations --test convert_boundary`. Compare [independently constructed Git objects](../tests/convert_objects.rs), [ref round trips](../tests/convert_refs.rs), [shelves and undo](../tests/convert_operations.rs) and [refusals with source snapshots](../tests/convert_boundary.rs).
