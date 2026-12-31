# Change the object format, not just the display width

Take the same file and compute a different digest. Is that enough to create a Git SHA-256 repository? No: a tree embeds raw IDs, a commit contains textual IDs and the index carries both object names and its own checksum. Changing a child changes the bytes of its ancestors. Git's [hash transition design](https://git-scm.com/docs/hash-function-transition) also describes interoperability between namespaces. Here we implement **one native format per repository**, not a translation service.

## Check both writers

Start in a fresh empty directory with an identity. Each iteration creates a separate repository. Git writes the initial index; cogit writes a commit, pack and two indexes that Git verifies. The failed `init` must not change the config or HEAD.

```sh
for format in sha1 sha256; do
  mkdir "$format"
  (
    cd "$format"
    cogit init --object-format="$format"
    g() { git --git-dir=.cogit --work-tree=. "$@"; }
    test "$(g rev-parse --show-object-format)" = "$format"
    printf 'A\n' >note
    blob=$(cogit hash-object note)
    test "$blob" = "$(g hash-object note)"
    case $format in
      sha1) width=40; other=sha256 ;;
      sha256) width=64; other=sha1 ;;
    esac
    test "${#blob}" -eq "$width"
    g add note
    tree=$(g write-tree)
    test "$(cogit write-tree)" = "$tree"
    tip=$(cogit save first)
    test "$(g rev-parse 'HEAD^{tree}')" = "$tree"
    test "$(g rev-parse HEAD:note)" = "$blob"
    cogit pack
    cogit multi-pack-index write
    cogit commit-graph write --split --changed-paths
    g multi-pack-index verify
    g commit-graph verify
    cp .cogit/config before
    if cogit init --object-format="$other"; then exit 1; fi
    cmp before .cogit/config
    test "$(g rev-parse HEAD)" = "$tip"
    cogit check --full
    g fsck --strict
    printf '%s: blob %s, index bytes ' "$format" "$blob"
    wc -c <.cogit/index
  )
done
```

On Git 2.54 and macOS, this one-entry index occupied 137 bytes with SHA-1 and 169 with SHA-256. Compare the 32-byte difference with the three wider fields (entry ID, cached tree ID and trailer) and the change in entry padding.

## Trace the width

- [Repository discovery](../src/repository.rs) selects SHA-1 for version 0 and SHA-256 for version 1 with `extensions.objectFormat=sha256`. Version 1 with only `refStorage=reftable` still uses SHA-1. Both declarations may coexist. Unknown, repeated or conflicting extensions fail before repair. `hash-object` outside a repository defaults to SHA-1; `-w` requires a repository.
- [HashKind and ObjectId](../src/object/id.rs) use RustCrypto `sha1` and `sha2`. The ID retains its algorithm even when two repositories are open in one process. [Loose storage](../src/object/store.rs) hashes the canonical frame before compression, not zlib output. For this blob, hash `blob 2` followed by NUL, `A` and LF. The loose path uses two hex digits for the directory and 38 or 62 for the basename.
- Let H be 20 or 32. [Tree entries](../src/object/tree.rs) hold H bytes. Commit, tag, [ref](../src/refs.rs) and files-reflog IDs use 2H hexadecimal characters. The absence sentinel for `update-ref` is **2H zeroes**. [Reftable](../src/refs/reftable/codec.rs) writes version 1 for SHA-1, version 2 with `s256` for SHA-256.
- The [index](../src/index.rs) retains its 40-byte stat prefix, then reads H bytes **before** the flags. Padding can absorb part of the difference. `TREE`, `link`, shared index names and trailers use the selected width. [Pack indexes](../src/pack/index.rs) have two H-byte trailers; REF_DELTA names a base by H bytes, but OFS_DELTA distances and CRC32 do not widen. [MIDX](../src/pack/midx/format.rs) and [commit graphs](../src/graph/format.rs) check hash version 1 or 2. A graph commit row is H + 16 bytes, including its tree ID. Bloom hashes do not change.
- [Recovery](../src/workspace.rs) checks the journal trailer and embedded indexes, including empty ones. [Operation records](../src/workspace/operations.rs), cursor checksums and [GC inventories](../src/gc/inventory.rs) must agree with the repository. A damaged optional lookup hint can fall back to verified storage; explicit verification must not accept a foreign format.

## Cost and boundaries

Hashing B framed bytes takes O(B) time with constant digest state. The loose writer also allocates a framed buffer and compresses it. The same blob body needs no extra compression I/O solely because of the hash choice, but each raw ID adds 12 bytes, each hex field adds 24 and each checksum adds 12. A flat array of N on-disk IDs costs N × H bytes; the tagged Rust value has room for either width. A tree with K entries grows by 12K bytes before compression. Index padding, pack deltas and compression mean the final file sizes do not follow that formula exactly. Files-log appends check existing ID fields, so their read cost grows with log bytes (16 MiB limit).

[Convert to a new directory](internals-convert.md) to change object format. [Local fetch and push](internals-transfer.md) require the same hash on both sides. There is no in-place conversion or dual-hash mapping. Do not copy refs, indexes, packs, recovery records or caches between formats. A binary rollback does not undo a format change. Stop writers and restore the **entire** matching backup in a separate directory; never infer the format of a populated repository with a lost config. [Reftable maintenance restrictions](internals-reftable.md) apply with either hash.

From the source root run `cargo test --locked --test hash_workflow --test hash_refs --test hash_index --test hash_pack --test hash_graph --test repository_format`. [Workflow tests](../tests/hash_workflow.rs) interrupt publication for all four hash/backend combinations and retain a shelf across GC in a SHA-256 files repository. [Format tests](../tests/repository_format.rs) snapshot the repository around invalid operations.
