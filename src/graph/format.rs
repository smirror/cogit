//! The single-file CGPH v1 layout. All integers in the file are big-endian.
use super::{CommitGraph, Row};
use crate::index::invalid;
use crate::object::ObjectId;
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, HashMap};
use std::io;

const NONE: u32 = 0x7000_0000;
const EXTRA: u32 = 0x8000_0000;
const RECORD: usize = 36;
pub(super) const LIMIT: usize = 128 * 1024 * 1024;

fn fanout(ids: &[ObjectId]) -> Vec<u8> {
    let mut counts = [0u32; 256];
    for id in ids {
        counts[id.as_bytes()[0] as usize] += 1;
    }
    for i in 1..256 {
        counts[i] += counts[i - 1];
    }
    counts.into_iter().flat_map(u32::to_be_bytes).collect()
}

pub(super) fn encode(graph: &CommitGraph, changed_paths: bool) -> io::Result<Vec<u8>> {
    let ids: Vec<_> = graph.rows.keys().copied().collect();
    let positions: HashMap<_, _> = ids
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i as u32))
        .collect();
    let mut oids = Vec::new();
    let mut data = Vec::new();
    let mut edges = Vec::new();
    let mut index = Vec::new();
    // Bloom hash version, probe count, bits per entry.
    let mut filters: Vec<u8> = [1u32, 7, 10]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
    for (id, row) in &graph.rows {
        oids.extend(id.as_bytes());
        data.extend(row.tree.as_bytes());
        let first = row.parents.first().map_or(NONE, |p| positions[p]);
        let second = match row.parents.as_slice() {
            [] | [_] => NONE,
            [_, p] => positions[p],
            [_, rest @ ..] => {
                let start = EXTRA | (edges.len() / 4) as u32;
                for (i, p) in rest.iter().enumerate() {
                    let last = if i + 1 == rest.len() { EXTRA } else { 0 };
                    edges.extend((positions[p] | last).to_be_bytes());
                }
                start
            }
        };
        data.extend(first.to_be_bytes());
        data.extend(second.to_be_bytes());
        if row.time >= 1 << 34 {
            return Err(invalid("commit timestamp exceeds 34 bits"));
        }
        data.extend(((u64::from(row.generation) << 34) | row.time).to_be_bytes());
        if changed_paths {
            filters.extend(&row.filter);
            index.extend(((filters.len() - 12) as u32).to_be_bytes());
        }
        if data.len() + edges.len() + filters.len() > LIMIT {
            return Err(invalid("commit-graph too large"));
        }
    }
    let mut chunks = vec![(b"OIDF", fanout(&ids)), (b"OIDL", oids), (b"CDAT", data)];
    if !edges.is_empty() {
        chunks.push((b"EDGE", edges));
    }
    if changed_paths {
        chunks.extend([(b"BIDX", index), (b"BDAT", filters)]);
    }
    let mut bytes = b"CGPH\x01\x01".to_vec();
    bytes.extend([chunks.len() as u8, 0]);
    chunks.push((&[0; 4], Vec::new()));
    let mut offset = 8 + 12 * chunks.len();
    for (name, body) in &chunks {
        bytes.extend(*name);
        bytes.extend((offset as u64).to_be_bytes());
        offset += body.len();
    }
    if offset + 20 > LIMIT {
        return Err(invalid("commit-graph too large"));
    }
    for (_, body) in chunks {
        bytes.extend(body);
    }
    bytes.extend(Sha1::digest(&bytes));
    Ok(bytes)
}

fn bad() -> io::Error {
    invalid("invalid commit-graph")
}

// Only called within a fixed-size record or after checking a chunk boundary.
fn word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}
fn oid(bytes: &[u8]) -> ObjectId {
    ObjectId::from_bytes(bytes[..20].try_into().unwrap())
}

fn chunks(bytes: &[u8]) -> io::Result<HashMap<&[u8], &[u8]>> {
    if bytes.len() < 28
        || bytes.len() > LIMIT
        || !bytes.starts_with(b"CGPH\x01\x01")
        || bytes[7] != 0
    {
        return Err(bad());
    }
    let (body, digest) = bytes.split_at(bytes.len() - 20);
    if Sha1::digest(body).as_slice() != digest {
        return Err(invalid("commit-graph checksum mismatch"));
    }
    let end = 8 + 12 * (usize::from(body[6]) + 1);
    let table = body.get(8..end).ok_or_else(bad)?.as_chunks::<12>().0;
    let offset = |entry: &[u8; 12]| {
        usize::try_from(u64::from_be_bytes(entry[4..].try_into().unwrap())).map_err(|_| bad())
    };
    let last = table.last().unwrap(); // count + one terminal record
    if offset(&table[0])? != end || last[..4] != [0; 4] || offset(last)? != body.len() {
        return Err(bad());
    }
    let mut result = HashMap::new();
    for [entry, next] in table.array_windows() {
        let name = &entry[..4];
        let chunk = body.get(offset(entry)?..offset(next)?).ok_or_else(bad)?;
        if name == [0; 4] || name == b"BASE" || result.insert(name, chunk).is_some() {
            return Err(bad());
        }
    }
    Ok(result)
}

pub(super) fn decode(bytes: &[u8]) -> io::Result<CommitGraph> {
    let chunks = chunks(bytes)?;
    let chunk = |key: &[u8]| chunks.get(key).copied();
    let oids = chunk(b"OIDL").ok_or_else(bad)?;
    let data = chunk(b"CDAT").ok_or_else(bad)?;
    let edges = chunk(b"EDGE").unwrap_or_default();
    let n = oids.len() / 20;
    if n == 0 || oids.len() != n * 20 || data.len() != n * RECORD || !edges.len().is_multiple_of(4)
    {
        return Err(bad());
    }
    let ids: Vec<_> = oids
        .as_chunks::<20>()
        .0
        .iter()
        .copied()
        .map(ObjectId::from_bytes)
        .collect();
    if ids.windows(2).any(|pair| pair[0] >= pair[1])
        || chunk(b"OIDF") != Some(fanout(&ids).as_slice())
    {
        return Err(bad());
    }
    let (index, filters) = match (chunk(b"BIDX"), chunk(b"BDAT")) {
        (None, None) => (&[][..], &[][..]),
        (Some(idx), Some(bits))
            if idx.len() == 4 * n
                && bits.len() >= 12
                && matches!(word(bits), 1 | 2)
                && word(&bits[4..]) == 7
                && word(&bits[8..]) == 10 =>
        {
            (idx, &bits[12..])
        }
        _ => return Err(bad()),
    };
    let mut rows = BTreeMap::new();
    let mut edge = 0;
    let mut offset = 0;
    let parent = |pos: u32| ids.get(pos as usize).copied().ok_or_else(bad);
    for (i, record) in data.as_chunks::<RECORD>().0.iter().enumerate() {
        let mut parents = Vec::new();
        let first = word(&record[20..]);
        let second = word(&record[24..]);
        if first != NONE {
            parents.push(parent(first)?);
        }
        if second != NONE {
            if first == NONE {
                return Err(bad());
            }
            if second & EXTRA == 0 {
                parents.push(parent(second)?);
            } else {
                // Require consecutive lists: malicious offsets must not make
                // many rows repeatedly expand the same unbounded EDGE list.
                if (second & !EXTRA) as usize != edge / 4 {
                    return Err(bad());
                }
                loop {
                    let entry = word(edges.get(edge..edge + 4).ok_or_else(bad)?);
                    edge += 4;
                    parents.push(parent(entry & !EXTRA)?);
                    if entry & EXTRA != 0 {
                        break;
                    }
                }
                if parents.len() < 3 {
                    return Err(bad());
                }
            }
        }
        let filter = if index.is_empty() {
            Vec::new()
        } else {
            let end = word(&index[i * 4..]) as usize;
            let bits = filters.get(offset..end).ok_or_else(bad)?;
            offset = end;
            bits.to_vec()
        };
        let packed = u64::from_be_bytes(record[28..].try_into().unwrap());
        rows.insert(
            ids[i],
            Row {
                tree: oid(record),
                parents,
                generation: (packed >> 34) as u32,
                time: packed & ((1 << 34) - 1),
                filter,
            },
        );
    }
    if edge != edges.len() || offset != filters.len() {
        return Err(bad());
    }
    for row in rows.values() {
        let expected = row
            .parents
            .iter()
            .map(|p| rows[p].generation)
            .max()
            .unwrap_or(0)
            + 1;
        if row.generation != expected {
            return Err(invalid("invalid commit-graph generation"));
        }
    }
    Ok(CommitGraph { rows })
}
