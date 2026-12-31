# Store blobs and build trees

[Feature guides](README.md) · Step 2 · [Previous: Repository](repository.md) · [Next: Staging](staging.md)

A blob stores file contents, not a filename or permissions. In the empty worktree from [Repository](repository.md), use the default SHA-1 format. Keep this shell open through [Restore](restore.md): later steps reuse variables such as `$tree`. Compare the ID you calculate with the ID Git calculates independently.

```sh
printf 'A\n' > note
blob=$(cogit hash-object note)
test "$blob" = "$(git hash-object --no-filters note)"
test "$blob" = "$(cogit hash -w note)"
cogit cat-file -t "$blob"
cogit cat -s "$blob"
cogit cat -p "$blob"
```

Expect `blob`, `2`, then `A` followed by a newline. `hash` is an alias for `hash-object`; `cat` is an alias for `cat-file`. Without `-w`, hashing needs no repository and saves nothing. With `-w`, it writes a loose object but **does not stage the file**.

## From bytes to an ID

For `note`, the bytes being hashed are `blob 2\0A\n`, where `\0` is one NUL byte. The [object ID](internals-hash.md) (SHA-1 by default) is calculated before compression. The store compresses the complete header and body with zlib and uses the first two hexadecimal digits as a directory under `.cogit/objects/`, with the remaining digits as the filename (38 for SHA-1, 62 for SHA-256).

The store limits object bodies to 128 MiB. Reads check the type, size, compressed stream boundary, and ID of the decompressed bytes. A truncated stream or trailing bytes are errors. A corrupt object at the destination is not silently replaced.

## Give the blob a name

```sh
tree=$(printf '100644 blob %s\tnote\n' "$blob" | cogit mktree)
cogit ls-tree "$tree"
test "$tree" = "$(cogit ls -z "$tree" | cogit mktree -z)"
```

`mktree` reads `mode type id<TAB>name` records and checks each target's type. `ls-tree` (`ls`) lists the direct children of a tree or commit. The regular file `note` has mode `100644`. An executable uses `100755`; a directory uses `40000` in storage. Changing only the executable bit changes the tree ID, not the blob ID.

A stored entry contains the mode, a space, the name, a NUL, and the raw ID (20 bytes for SHA-1, 32 for SHA-256). Trees sort as if directory names ended with `/`. Use `-z` on **both** commands for raw names; quoted display names are not input syntax. `cat-file -p` lists a tree but prints a blob, commit or [annotated tag](branches.md) body. `-s` always reports the uncompressed body size, not the display length.

## Change the storage, not the ID

In a separate idle practice repository, the local `cogit pack` command adds a self-contained v2 `.pack` and `.idx` under `.cogit/objects/pack/`. It includes unreferenced objects and leaves loose files and old packs in place, so it can **increase** disk usage. This is different from [packing refs](history.md#follow-a-name-instead-of-a-parent) or [reclaiming space](check.md).

A read tries the loose file first. Only a missing copy permits pack lookup; corruption is an error. The pack index maps an ID to an offset. For a single lookup across multiple packs, `cogit multi-pack-index write` builds an optional [Git MIDX v1](internals-midx.md). `cogit multi-pack-index verify` checks every pair and location. An unusable hint falls back to the individual pack indexes. A delta names a base by offset or ID within the pack. Reconstruct the body, then hash the same header and bytes as before. `cogit check --full` verifies packed copies even when a loose copy exists. To inspect the physical entries instead of following refs, use [`cogit verify-pack -v`](internals-pack.md#read-a-pack-report). It shows where each entry starts and which object a delta needs. Use the [pack lab](internals-pack.md) to test packed-only reads in isolated fixtures, **not** by deleting your loose files.

[Object store](../src/object/store.rs) · [Tree format](../src/object/tree.rs) · [Blob tests](../tests/object_store.rs) · [Tree tests](../tests/tree.rs)
