# Stage one change without rewriting every name

[Implementation labs](internals.md) · [Stat and cache-tree](internals-index.md) · [Split codec](../src/index/split.rs)

A flat index is easy to publish: write the sorted records and checksum into `index.lock`, then rename it. Editing the last of 1,000 files rewrites 999 unchanged records. Updating bytes in place would sacrifice atomic replacement and would not handle inserting a longer name. **Split index reduces the bytes replaced, not the number of paths staged.** It is independent of sparse checkout.

## Read a delta by hand

Git keeps a full index at `sharedindex.<hex checksum>`. The mutable `index` has its own header, records and checksum. Its mandatory `link` extension contains the base's 20- or 32-byte checksum, a delete bitmap and a replace bitmap, in that order. These are index checksums, not IDs of blobs in the object store.

Consider the base `[b, d, f]`. Delete `b`, edit `f`, and add `a`:

| Original slot | Delete | Replace | Result before merging additions |
| --- | ---: | ---: | --- |
| 0: `b` | 1 | 0 | omitted |
| 1: `d` | 0 | 0 | unchanged `d` |
| 2: `f` | 0 | 1 | new content, old name `f` |

The delta records are **`[unnamed, a]`**, not `[a, f]`. The first replacement bit consumes the first unnamed record. Deleting slot 0 must not renumber slot 2. Merge the remaining named records in byte-path and stage order to get `[a, d, f]`. Reading the delta alone would lose `d` and the identity of `f`.

Git compresses each bitmap with EWAH. All integers are big-endian. Read a 32-bit bit length, a 32-bit encoded word count, that many 64-bit words and a 32-bit index of the last marker word. Within a marker, bit 0 selects a zero or one fill, bits 1–32 count repeated 64-bit words and bits 33–63 count literal words immediately following it. Slots start at the low bit of the first expanded word. The example's replace bitmap has length 3, marker `0x200000000` (one literal), literal `4` and final marker index 0. An empty bitmap still has a zero marker. See Git's [index format](https://git-scm.com/docs/gitformat-index), [split-index.c](https://github.com/git/git/blob/v2.54.0/split-index.c) and [EWAH serialization](https://github.com/git/git/blob/v2.54.0/ewah/ewah_io.c).

## Try it in a disposable repository

Run from the source root. The example compares both readers, then removes the dependency on the base. No commit or identity is needed.

```sh
cargo build --locked --release --bin cogit
(
  set -eu
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  env -i PATH="$PATH" HOME="$tmp" GIT_CONFIG_NOSYSTEM=1 BIN="$PWD/target/release/cogit" sh -eu <<'SH'
  cd "$HOME"
  native() { git --git-dir=.cogit --work-tree=. "$@"; }
  "$BIN" init
  printf old >b; printf keep >d; printf last >f
  "$BIN" add b d f
  "$BIN" update-index --split-index
  base=$(native rev-parse --shared-index-path)
  wc -c "$base" .cogit/index
  rm b; printf new >f; printf first >a
  "$BIN" add -A
  test "$(native rev-parse --shared-index-path)" = "$base"
  test "$(native ls-files --stage)" = "$("$BIN" ls-files --stage)"
  native ls-files
  wc -c .cogit/index
  "$BIN" update-index --no-split-index
  test -z "$(native rev-parse --shared-index-path)"
  wc -c .cogit/index
SH
)
```

Expect `a`, `d`, `f`. With three one-byte names the overlay actually grows from 100 to **244 bytes**, larger than the **224-byte** flat index. Both nonempty maps need a literal and both delta entries need 64 bytes. Try changing only the last file in a much larger base instead.

## What cogit checks and writes

- [The record parser](../src/index.rs) verifies checksums before resolving names. [The split reader](../src/index/split.rs) opens a regular base without following a final symlink, requires the trailer to match the requested filename, rejects nested links and validates even records slated for deletion. An all-zero base ID means no file is required; a missing nonzero base is an error, not an empty snapshot.
- Expansion bounds runs by the verified base length, checks literal counts, padding bits and the last marker, and rejects overlapping operations, missing or named replacements and invalid final ordering. It merges two sorted streams rather than sorting malformed input into apparent validity.
- `update-index --split-index` writes and syncs a full base before publishing the overlay. A pre-existing destination must match byte for byte; it is never overwritten. Ordinary publications compare complete records, including stat and extended flags, against that same base. The [index lock](../src/index.rs) rechecks state before renaming the new index. `--no-split-index` writes one self-contained index.
- Unlike [Git's automatic rollover and expiry](https://git-scm.com/docs/git-update-index#_split_index), cogit uses explicit re-splitting to choose a fresh base and does not prune old bases. A failed publication can leave an unused base. Back up the index **and** its referenced base together. If the base is damaged, restore a verified pair before updating. Do not reconstruct it from HEAD: staged content may differ. [Index v4 compression](internals-index.md#how-does-index-v4-compress-paths) also works here. Decode the overlay and shared file with **independent** previous names, starting with empty bytes in each. An unnamed replacement is decoded before it inherits the old name. Changing the overlay version leaves the immutable base alone; re-splitting creates a base in the selected format. Split output omits the optional `TREE` cache.

## Measure the trade-off

```sh
cargo test --locked --test split_index
python3 -B scripts/lab_split.py target/release/cogit
```

The [integration tests](../tests/split_index.rs) take turns with Git across word boundaries, compare staged entries against an independent flat index, and check that bad links and missing, misnamed or symlinked bases stop updates without replacing the index. The [lab](../scripts/lab_split.py) stages `f0999` among 1,000 five-byte names. It resets identical input bytes per layout, sets old mtimes on unchanged files, pre-stores the edited blob and checks both listings after every run. Six warm samples per case after one discarded round, alternating order; median elapsed CLI time and peak resident memory on Apple M4 Pro, macOS 27.3.1, Rust 1.101.0 release and Git 2.54.0:

| Writer | Layout | Wall ms | Peak RSS MiB | New `index` bytes |
| --- | --- | ---: | ---: | ---: |
| Git | flat | 14.23 | 7.06 | 72,032 |
| Git | split | 14.97 | 7.06 | 172 |
| cogit | flat | 29.57 | 4.62 | 72,032 |
| cogit | split | 28.86 | 4.49 | 172 |

The 172 bytes are the empty overlay (100), one unnamed v2 entry (64) and one extra literal (8). The 72,032-byte base remains on disk. These are logical index sizes, not total I/O: cogit also records undo and recovery snapshots. The small timing differences do not establish a speedup. For bounded names, comparing and merging N base and K delta records costs O(N + K) time and memory before separate path validation. Both maps together need at most `16 × ceil(N / 64)` bytes of decoded words. The CLI still reads and validates the base, walks paths and constructs ordered maps. Raw reference measurements: `target/internals/split-measured.log`.
