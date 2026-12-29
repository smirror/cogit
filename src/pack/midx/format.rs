//! Single-file Git MIDX v1. No base indexes or bitmap extensions.
use super::{Index, Location};
use crate::pack::{invalid, HashKind, ObjectId, MAX_COUNT, MAX_PACK, MAX_PAIRS};
use std::collections::BTreeMap;
use std::io;

// Leave room for .pack instead of .idx.
const MAX_NAME: usize = 254;
const HEADER: &[u8] = b"MIDX\x01";
const INDIRECT: u32 = 1 << 31;

// Allow an indirect 64-bit offset for every object and 1,024 names.
pub(super) fn limit(kind: HashKind) -> usize {
    (kind.len() + 16) * MAX_COUNT + (MAX_NAME + 1) * MAX_PAIRS + 2048
}

fn bad() -> io::Error {
    invalid("invalid or unsupported multi-pack-index")
}

pub(super) fn valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME
        && !name.starts_with('.')
        && name.ends_with(".idx")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn fanout(ids: impl Iterator<Item = ObjectId>) -> [u32; 256] {
    let mut counts = [0; 256];
    for id in ids {
        counts[id.as_bytes()[0] as usize] += 1;
    }
    for i in 1..256 {
        counts[i] += counts[i - 1];
    }
    counts
}

pub(super) fn encode(
    names: &[String],
    rows: &BTreeMap<ObjectId, Location>,
    kind: HashKind,
) -> Vec<u8> {
    let mut packs = Vec::new();
    for name in names {
        packs.extend(name.as_bytes());
        packs.push(0);
    }
    packs.resize(packs.len().next_multiple_of(4), 0);
    let counts: Vec<_> = fanout(rows.keys().copied())
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
    let mut ids = Vec::new();
    let mut offsets = Vec::new();
    for (id, location) in rows {
        ids.extend(id.as_bytes());
        offsets.extend((location.pack as u32).to_be_bytes());
        // MAX_PACK keeps every offset in the direct table.
        offsets.extend((location.offset as u32).to_be_bytes());
    }
    let chunks = [
        (b"PNAM", packs),
        (b"OIDF", counts),
        (b"OIDL", ids),
        (b"OOFF", offsets),
        (&[0; 4], Vec::new()),
    ];
    let mut bytes = HEADER.to_vec();
    bytes.extend([kind.version(), 4, 0]);
    bytes.extend((names.len() as u32).to_be_bytes());
    let mut offset = 12 + chunks.len() * 12;
    for (key, data) in &chunks {
        bytes.extend(*key);
        bytes.extend((offset as u64).to_be_bytes());
        offset += data.len();
    }
    for (_, data) in chunks {
        bytes.extend(data);
    }
    bytes.extend(kind.digest(&bytes).as_bytes());
    bytes
}

// Only used on fixed-width records after checking their enclosing bounds.
fn word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

fn wide(bytes: &[u8]) -> io::Result<usize> {
    usize::try_from(u64::from_be_bytes(bytes.try_into().unwrap())).map_err(|_| bad())
}

pub(super) fn decode(bytes: &[u8], kind: HashKind) -> io::Result<Index> {
    let width = kind.len();
    if bytes.len() < 12 + width
        || bytes.len() > limit(kind)
        || !bytes.starts_with(HEADER)
        || bytes[5] != kind.version()
        || bytes[7] != 0
    {
        return Err(bad());
    }
    let (body, checksum) = bytes.split_at(bytes.len() - width);
    if kind.digest(body).as_bytes() != checksum {
        return Err(invalid("bad multi-pack-index checksum"));
    }
    let count = word(&body[8..]) as usize;
    if !(1..=MAX_PAIRS).contains(&count) {
        return Err(bad());
    }
    let end = 12 + 12 * (usize::from(body[6]) + 1);
    let table = body.get(12..end).ok_or_else(bad)?.as_chunks::<12>().0;
    let last = table.last().unwrap(); // includes the mandatory terminator
    if wide(&table[0][4..])? != end || last[..4] != [0; 4] || wide(&last[4..])? != body.len() {
        return Err(bad());
    }
    let mut chunks = BTreeMap::new();
    for pair in table.windows(2) {
        let key = &pair[0][..4];
        let data = body
            .get(wide(&pair[0][4..])?..wide(&pair[1][4..])?)
            .ok_or_else(bad)?;
        if chunks.insert(key, data).is_some() {
            return Err(bad());
        }
    }
    let mut required = |key: &[u8]| chunks.remove(key).ok_or_else(bad);
    let packs = required(b"PNAM")?;
    let counts = required(b"OIDF")?;
    let ids = required(b"OIDL")?;
    let offsets = required(b"OOFF")?;
    let large = chunks.remove(b"LOFF".as_slice()).unwrap_or_default();
    let n = ids.len() / width;
    if !chunks.is_empty()
        || counts.len() != 1024
        || !(1..=MAX_COUNT).contains(&n)
        || ids.len() != n * width
        || offsets.len() != n * 8
        || !large.len().is_multiple_of(8)
        || large.len() > n * 8
        || !packs.len().is_multiple_of(4)
        || packs.len() > (count * (MAX_NAME + 1)).next_multiple_of(4)
    {
        return Err(bad());
    }
    // Git also indexes non-hash names. Accept bounded basenames, never
    // path components or separators. Only the final padding may be empty.
    let mut names = Vec::with_capacity(count);
    let mut rest = packs;
    for _ in 0..count {
        let end = rest.iter().position(|&b| b == 0).ok_or_else(bad)?;
        let name = std::str::from_utf8(&rest[..end]).map_err(|_| bad())?;
        if !valid_name(name) || names.last().is_some_and(|s: &String| s.as_str() >= name) {
            return Err(bad());
        }
        names.push(name.to_owned());
        rest = &rest[end + 1..];
    }
    if rest.len() > 3 || rest.iter().any(|&b| b != 0) {
        return Err(bad());
    }
    let mut rows = Vec::with_capacity(n);
    let mut used = vec![false; large.len() / 8];
    for (oid, loc) in ids.chunks_exact(width).zip(offsets.as_chunks::<8>().0) {
        let id = kind.from_slice(oid)?;
        let pack = word(loc) as usize;
        let raw = word(&loc[4..]);
        let offset = if raw & INDIRECT == 0 {
            raw as usize
        } else {
            let slot = (raw & !INDIRECT) as usize;
            if slot >= used.len() || used[slot] {
                return Err(bad());
            }
            used[slot] = true;
            wide(&large[8 * slot..8 * slot + 8])?
        };
        if pack >= count || !(12..MAX_PACK - width).contains(&offset) {
            return Err(bad());
        }
        rows.push((id, Location { pack, offset }));
    }
    let fanout = fanout(rows.iter().map(|row| row.0));
    if used.contains(&false)
        || rows.windows(2).any(|w| w[0].0 >= w[1].0)
        || !counts
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_be_bytes)
            .eq(fanout)
    {
        return Err(bad());
    }
    Ok(Index {
        names,
        rows,
        fanout,
    })
}
