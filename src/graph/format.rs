//! CGPH v1, either standalone or one layer of a chain. All integers in the file are big-endian.
use super::{CommitGraph, Row};
use crate::index::invalid;
use crate::object::{HashKind, ObjectId};
use std::collections::HashMap;
use std::io;

const NONE: u32 = 0x7000_0000;
const EXTRA: u32 = 0x8000_0000;
pub(super) const LIMIT: usize = 128 * 1024 * 1024;

type Chunks<'a> = HashMap<&'a [u8], &'a [u8]>;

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

pub(super) fn encode(
    hash: HashKind,
    graph: &CommitGraph,
    changed_paths: bool,
    bases: &[ObjectId],
    base_ids: &[ObjectId],
) -> io::Result<(ObjectId, Vec<u8>)> {
    for &id in bases.iter().chain(base_ids) {
        hash.check(id)?;
    }
    let ids: Vec<_> = graph.rows.keys().copied().collect();
    let positions: HashMap<_, _> = base_ids
        .iter()
        .chain(&ids)
        .enumerate()
        .map(|(i, &id)| (id, i as u32))
        .collect();
    let position = |p: &ObjectId| positions.get(p).copied().ok_or_else(bad);
    let mut oids = Vec::new();
    let mut data = Vec::new();
    let mut edges = Vec::new();
    let mut dates = Vec::new();
    let mut overflow = Vec::new();
    let mut index = Vec::new();
    // Bloom hash version, probe count, bits per entry.
    let mut filters: Vec<u8> = [1u32, 7, 10]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
    for (id, row) in &graph.rows {
        oids.extend_from_slice(hash.check(*id)?.as_bytes());
        data.extend_from_slice(hash.check(row.tree)?.as_bytes());
        let first = row.parents.first().map_or(Ok(NONE), position)?;
        let second = match row.parents.as_slice() {
            [] | [_] => NONE,
            [_, p] => position(p)?,
            [_, rest @ ..] => {
                let start = EXTRA | (edges.len() / 4) as u32;
                for (i, p) in rest.iter().enumerate() {
                    let last = if i + 1 == rest.len() { EXTRA } else { 0 };
                    edges.extend((position(p)? | last).to_be_bytes());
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
        if let Some(date) = row.corrected {
            let delta = date - row.time;
            if delta < u64::from(EXTRA) {
                dates.extend((delta as u32).to_be_bytes());
            } else {
                dates.extend((EXTRA | (overflow.len() / 8) as u32).to_be_bytes());
                overflow.extend(delta.to_be_bytes());
            }
        }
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
    if !dates.is_empty() {
        chunks.push((b"GDA2", dates));
    }
    if !overflow.is_empty() {
        chunks.push((b"GDO2", overflow));
    }
    if changed_paths {
        chunks.extend([(b"BIDX", index), (b"BDAT", filters)]);
    }
    if !bases.is_empty() {
        chunks.push((
            b"BASE",
            bases.iter().flat_map(|id| id.as_bytes()).copied().collect(),
        ));
    }
    let mut bytes = b"CGPH\x01".to_vec();
    bytes.extend([
        hash.version(),
        chunks.len() as u8,
        u8::try_from(bases.len()).map_err(|_| bad())?,
    ]);
    chunks.push((&[0; 4], Vec::new()));
    let mut offset = 8 + 12 * chunks.len();
    for (name, body) in &chunks {
        bytes.extend(*name);
        bytes.extend((offset as u64).to_be_bytes());
        offset += body.len();
    }
    if offset + hash.len() > LIMIT {
        return Err(invalid("commit-graph too large"));
    }
    for (_, body) in chunks {
        bytes.extend(body);
    }
    let id = hash.digest(&bytes);
    bytes.extend_from_slice(id.as_bytes());
    Ok((id, bytes))
}

fn bad() -> io::Error {
    invalid("invalid commit-graph")
}

// Only called within a fixed-size record or after checking a chunk boundary.
fn word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

pub(super) fn check_version(hash: HashKind, bytes: &[u8]) -> io::Result<()> {
    if !bytes.starts_with(b"CGPH\x01") || bytes.get(5) != Some(&hash.version()) {
        return Err(bad());
    }
    Ok(())
}

pub(super) fn digest(hash: HashKind, bytes: &[u8]) -> io::Result<ObjectId> {
    check_version(hash, bytes)?;
    if bytes.len() < 8 + hash.len() || bytes.len() > LIMIT {
        return Err(bad());
    }
    let (body, trailer) = bytes.split_at(bytes.len() - hash.len());
    let id = hash.digest(body);
    if id.as_bytes() != trailer {
        return Err(invalid("commit-graph checksum mismatch"));
    }
    Ok(id)
}

fn chunks(hash: HashKind, bytes: &[u8]) -> io::Result<(ObjectId, Chunks<'_>)> {
    let id = digest(hash, bytes)?;
    let body = &bytes[..bytes.len() - hash.len()];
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
        if name == [0; 4] || result.insert(name, chunk).is_some() {
            return Err(bad());
        }
    }
    Ok((id, result))
}

pub(super) fn bases(hash: HashKind, bytes: &[u8]) -> io::Result<Vec<ObjectId>> {
    let (_, chunks) = chunks(hash, bytes)?;
    base_ids(hash, &chunks, bytes[7])
}

fn base_ids(hash: HashKind, chunks: &Chunks<'_>, count: u8) -> io::Result<Vec<ObjectId>> {
    let base = chunks.get(b"BASE".as_slice()).copied();
    let bytes = base.unwrap_or_default();
    if base.is_some() != (count != 0) || bytes.len() != hash.len() * usize::from(count) {
        return Err(invalid("invalid commit-graph base count"));
    }
    bytes
        .chunks_exact(hash.len())
        .map(|raw| hash.from_slice(raw))
        .collect()
}

// Positions are global (concatenated layer-local OIDL lists), while
// EDGE offsets, Bloom indexes and generation overflow offsets are local.
pub(super) fn decode(
    hash: HashKind,
    bytes: &[u8],
    bases: &[ObjectId],
    positions: &mut Vec<ObjectId>,
    graph: &mut CommitGraph,
) -> io::Result<ObjectId> {
    let (digest, chunks) = chunks(hash, bytes)?;
    let chunk = |key: &[u8]| chunks.get(key).copied();
    if base_ids(hash, &chunks, bytes[7])? != bases {
        return Err(invalid("invalid commit-graph base chain"));
    }
    let oids = chunk(b"OIDL").ok_or_else(bad)?;
    let data = chunk(b"CDAT").ok_or_else(bad)?;
    let edges = chunk(b"EDGE").unwrap_or_default();
    let width = hash.len();
    let record_size = width + 16; // Tree ID, two parent positions, generation/time.
    let n = oids.len() / width;
    if n == 0
        || oids.len() != n * width
        || data.len() != n * record_size
        || !edges.len().is_multiple_of(4)
    {
        return Err(bad());
    }
    let ids = oids
        .chunks_exact(width)
        .map(|raw| hash.from_slice(raw))
        .collect::<io::Result<Vec<_>>>()?;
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
    let dates = chunk(b"GDA2");
    let overflow = chunk(b"GDO2").unwrap_or_default();
    if dates.is_some_and(|d| d.len() != 4 * n) || !overflow.len().is_multiple_of(8) {
        return Err(bad());
    }
    let mut overflow_pos = 0;
    positions.extend_from_slice(&ids);
    let rows = &mut graph.rows;
    let mut edge = 0;
    let mut offset = 0;
    let parent = |pos: u32| positions.get(pos as usize).copied().ok_or_else(bad);
    for (i, record) in data.chunks_exact(record_size).enumerate() {
        let (tree, fields) = record.split_at(width);
        let mut parents = Vec::new();
        let first = word(fields);
        let second = word(&fields[4..]);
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
        let packed = u64::from_be_bytes(fields[8..].try_into().unwrap());
        let time = packed & ((1 << 34) - 1);
        let corrected = if let Some(dates) = dates {
            let value = word(&dates[i * 4..]);
            let delta = if value & EXTRA == 0 {
                u64::from(value)
            } else {
                if (value & !EXTRA) as usize != overflow_pos / 8 {
                    return Err(bad());
                }
                let bytes = overflow
                    .get(overflow_pos..overflow_pos + 8)
                    .ok_or_else(bad)?;
                overflow_pos += 8;
                u64::from_be_bytes(bytes.try_into().unwrap())
            };
            Some(time.checked_add(delta).ok_or_else(bad)?)
        } else {
            None
        };
        if rows
            .insert(
                ids[i],
                Row {
                    tree: hash.from_slice(tree)?,
                    parents,
                    generation: (packed >> 34) as u32,
                    time,
                    corrected,
                    filter,
                },
            )
            .is_some()
        {
            return Err(invalid("duplicate commit across graph layers"));
        }
    }
    if edge != edges.len() || offset != filters.len() || overflow_pos != overflow.len() {
        return Err(bad());
    }
    for id in ids {
        let row = &rows[&id];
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
        if let Some(date) = row.corrected {
            let mut expected = row.time.max(1);
            for parent in &row.parents {
                let prior = rows[parent].corrected.ok_or_else(bad)?;
                expected = expected.max(prior.checked_add(1).ok_or_else(bad)?);
            }
            if date != expected {
                return Err(invalid("invalid corrected commit date"));
            }
        }
    }
    Ok(digest)
}
