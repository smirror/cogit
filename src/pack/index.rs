//! Git pack index v2. IDs, CRCs and offsets share one ID-sorted row number.
use super::{invalid, HashKind, ObjectId, MAX_COUNT};
use std::io;

const HEADER: &[u8] = b"\xfftOc\0\0\0\x02";
const TABLES: usize = 8 + 256 * 4;
const LARGE: u32 = 1 << 31;

// ID, CRC, direct and optional large offset per row, then two checksums.
pub(super) fn limit(kind: HashKind) -> usize {
    TABLES + (kind.len() + 16) * MAX_COUNT + 2 * kind.len()
}

#[derive(Clone, Copy)]
pub(super) struct Row {
    pub id: ObjectId,
    pub crc: u32,
    pub offset: usize,
}

fn fanout(rows: &[Row]) -> [u32; 256] {
    let mut counts = [0; 256];
    for row in rows {
        counts[row.id.as_bytes()[0] as usize] += 1;
    }
    for i in 1..256 {
        counts[i] += counts[i - 1];
    }
    counts
}

pub(super) fn encode(rows: &mut [Row], hash: ObjectId) -> Vec<u8> {
    rows.sort_unstable_by_key(|row| row.id);
    let mut out = HEADER.to_vec();
    for n in fanout(rows) {
        out.extend_from_slice(&n.to_be_bytes());
    }
    for row in rows.iter() {
        out.extend_from_slice(row.id.as_bytes());
    }
    for row in rows.iter() {
        out.extend_from_slice(&row.crc.to_be_bytes());
    }
    // The output pack size cap keeps every offset in the direct 31-bit table.
    for row in rows {
        out.extend_from_slice(&(row.offset as u32).to_be_bytes());
    }
    out.extend_from_slice(hash.as_bytes());
    out.extend_from_slice(hash.kind().digest(&out).as_bytes());
    out
}

fn word(bytes: &[u8], pos: usize) -> u32 {
    u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap())
}

pub(super) fn decode(bytes: &[u8], kind: HashKind) -> io::Result<(Vec<Row>, ObjectId)> {
    let width = kind.len();
    if bytes.len() < TABLES + 2 * width || !bytes.starts_with(HEADER) {
        return Err(invalid("expected Git pack index v2"));
    }
    let end = bytes.len() - 2 * width;
    if kind.digest(&bytes[..end + width]).as_bytes() != &bytes[end + width..] {
        return Err(invalid("bad pack index checksum"));
    }
    let count = word(bytes, TABLES - 4) as usize;
    if count > MAX_COUNT || end < TABLES + count * (width + 8) {
        return Err(invalid("invalid pack index count"));
    }
    let crc = TABLES + count * width;
    let offsets = crc + count * 4;
    let large = offsets + count * 4;
    let extra = end - large;
    if !extra.is_multiple_of(8) || extra / 8 > count.saturating_sub(1) {
        return Err(invalid("bad pack index length"));
    }
    let mut used = vec![false; extra / 8];
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let pos = TABLES + i * width;
        let id = kind.from_slice(&bytes[pos..pos + width])?;
        let n = word(bytes, offsets + i * 4);
        let offset = if n & LARGE == 0 {
            n as usize
        } else {
            let slot = (n & !LARGE) as usize;
            if slot >= used.len() || used[slot] {
                return Err(invalid("bad large pack offset reference"));
            }
            used[slot] = true;
            let pos = large + 8 * slot;
            usize::try_from(u64::from_be_bytes(bytes[pos..pos + 8].try_into().unwrap()))
                .map_err(|_| invalid("pack offset overflow"))?
        };
        rows.push(Row {
            id,
            offset,
            crc: word(bytes, crc + 4 * i),
        });
    }
    if used.contains(&false) || rows.windows(2).any(|w| w[0].id >= w[1].id) {
        return Err(invalid("unused large offset or unordered pack index"));
    }
    for (i, n) in fanout(&rows).into_iter().enumerate() {
        if word(bytes, 8 + 4 * i) != n {
            return Err(invalid("incorrect pack index fanout"));
        }
    }
    Ok((rows, kind.from_slice(&bytes[end..end + width])?))
}
