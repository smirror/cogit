use super::index::Row;
use super::{byte, charge, crc, delta, invalid, kind_name, HashKind, ObjectId};
use flate2::{Decompress, FlushDecompress, Status};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::io::{self, Write};

pub(super) const MAX_DEPTH: usize = 64;

struct Entry {
    row: Row,
    start: usize,
    end: usize,
    size: usize,
    kind: u8,
    base: Option<usize>,
}

struct Resolved {
    kind: &'static str,
    depth: usize,
    body: Vec<u8>,
}

pub(super) struct Pack {
    pub(super) data: Vec<u8>,
    entries: Vec<Entry>,
    // The index is ID-sorted, but verify-pack describes the physical stream.
    order: Vec<usize>,
}

// The next indexed offset (or trailer) gives an exact compressed length.
// EOF without StreamEnd is not success, even if all expected bytes appeared.
fn inflate(input: &[u8], size: usize) -> io::Result<Vec<u8>> {
    let mut rest = input;
    let out = inflate_one(&mut rest, size)?;
    if !rest.is_empty() {
        return Err(invalid("pack entry length mismatch"));
    }
    Ok(out)
}

pub(super) fn inflate_one(input: &mut &[u8], size: usize) -> io::Result<Vec<u8>> {
    let mut z = Decompress::new(true);
    let mut out = Vec::new();
    let mut chunk = [0; 32768];
    loop {
        let consumed = z.total_in() as usize;
        let limit = chunk.len().min(size - out.len() + 1);
        let status = z.decompress(
            &input[consumed..],
            &mut chunk[..limit],
            FlushDecompress::None,
        )?;
        let produced = z.total_out() as usize - out.len();
        if produced > size - out.len() {
            return Err(invalid("inflated pack entry exceeds declared size"));
        }
        out.extend_from_slice(&chunk[..produced]);
        if status == Status::StreamEnd {
            if out.len() != size {
                return Err(invalid("pack entry length mismatch"));
            }
            *input = &input[z.total_in() as usize..];
            return Ok(out);
        }
        if produced == 0 && consumed == z.total_in() as usize {
            return Err(invalid("truncated packed zlib stream"));
        }
    }
}

pub(super) fn header(input: &mut &[u8]) -> io::Result<(u8, usize)> {
    let first = byte(input)?;
    let kind = (first >> 4) & 7;
    let mut size = (first & 15) as usize;
    if first >= 128 {
        size = delta::size(input, size, 4)?;
    }
    Ok((kind, size))
}

pub(super) fn distance(input: &mut &[u8], offset: usize) -> io::Result<usize> {
    let n = crate::offset::read(input)?;
    if n == 0 || n > offset {
        return Err(invalid("invalid offset delta distance"));
    }
    Ok(offset - n)
}

// Stream the canonical frame without allocating another copy of each body.
fn matches_id<D: Digest>(id: ObjectId, header: &str, body: &[u8]) -> bool {
    D::new().chain_update(header).chain_update(body).finalize()[..] == id.as_bytes()[..]
}

impl Pack {
    pub fn parse(data: Vec<u8>, rows: &[Row], hash: ObjectId) -> io::Result<Self> {
        let width = hash.kind().len();
        if data.len() < 12 + width || !data.starts_with(b"PACK\0\0\0\x02") {
            return Err(invalid("expected Git pack v2"));
        }
        let trailer = data.len() - width;
        if hash.as_bytes() != &data[trailer..] || hash.kind().digest(&data[..trailer]) != hash {
            return Err(invalid("bad pack checksum or mismatched index"));
        }
        if data[8..12] != (rows.len() as u32).to_be_bytes() {
            return Err(invalid("mismatched pack count"));
        }
        // Retain ID order for REF_DELTA; sort a permutation for compressed
        // boundaries and OFS_DELTA. A base must itself be an indexed entry.
        let mut order: Vec<_> = (0..rows.len()).collect();
        order.sort_unstable_by_key(|&i| rows[i].offset);
        if order.first().map_or(trailer, |&i| rows[i].offset) != 12 {
            return Err(invalid("gap before first pack entry"));
        }
        let mut ends = vec![trailer; rows.len()];
        for pair in order.windows(2) {
            ends[pair[0]] = rows[pair[1]].offset;
        }
        let mut entries = Vec::with_capacity(rows.len());
        for (&row, end) in rows.iter().zip(ends) {
            if row.offset >= end || end > trailer {
                return Err(invalid("invalid or duplicate pack offset"));
            }
            let mut input = &data[row.offset..end];
            if row.crc != crc(input) {
                return Err(invalid("bad pack entry CRC"));
            }
            let (kind, size) = header(&mut input)?;
            let base = match kind {
                1..=4 => None,
                6 => {
                    let offset = distance(&mut input, row.offset)?;
                    let pos = order
                        .binary_search_by_key(&offset, |&i| rows[i].offset)
                        .map_err(|_| invalid("offset delta base is not an entry"))?;
                    Some(order[pos])
                }
                7 => {
                    let id = input
                        .split_off(..width)
                        .ok_or_else(|| invalid("short reference delta"))?;
                    Some(
                        rows.binary_search_by(|r| r.id.as_bytes().cmp(id))
                            .map_err(|_| invalid("missing reference delta base (thin pack)"))?,
                    )
                }
                _ => return Err(invalid("invalid pack object type")),
            };
            entries.push(Entry {
                row,
                start: end - input.len(),
                end,
                size,
                kind,
                base,
            });
        }
        Ok(Self {
            data,
            entries,
            order,
        })
    }

    pub fn ids(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.entries.iter().map(|e| e.row.id)
    }

    pub fn contains(&self, id: &ObjectId) -> bool {
        self.entries.binary_search_by_key(id, |e| e.row.id).is_ok()
    }

    /// Memory retained for the compressed stream and its decoded tables.
    pub fn size(&self) -> usize {
        self.data.len() + self.entries.len() * (size_of::<Entry>() + size_of::<usize>())
    }

    pub fn rows(&self) -> impl Iterator<Item = Row> + '_ {
        self.entries.iter().map(|e| e.row)
    }

    pub fn read_at(&self, id: &ObjectId, offset: usize) -> io::Result<Vec<u8>> {
        let pos = self
            .order
            .binary_search_by_key(&offset, |&i| self.entries[i].row.offset)
            .map_err(|_| invalid("multi-pack-index offset is not an entry"))?;
        let i = self.order[pos];
        if self.entries[i].row.id != *id {
            return Err(invalid("multi-pack-index offset names another object"));
        }
        let mut budget = super::MAX_WORK;
        self.raw(i, &mut budget)
    }

    pub fn verify(&self, budget: &mut usize) -> io::Result<()> {
        for i in 0..self.entries.len() {
            self.resolve(i, budget)?;
        }
        Ok(())
    }

    /// This is a verification pass, not a dump of untrusted index rows.
    pub fn report(&self, budget: &mut usize, out: &mut Vec<u8>) -> io::Result<()> {
        let mut counts = [0usize; MAX_DEPTH + 1];
        for &i in &self.order {
            let e = &self.entries[i];
            let object = self.resolve(i, budget)?;
            counts[object.depth] += 1;
            // Git prints the inflated *program* length for a delta. The span
            // on disk includes its entry header and base locator as well.
            write!(
                out,
                "{} {:<6} {} {} {}",
                e.row.id,
                object.kind,
                e.size,
                e.end - e.row.offset,
                e.row.offset
            )?;
            if let Some(base) = e.base {
                write!(out, " {} {}", object.depth, self.entries[base].row.id)?;
            }
            writeln!(out)?;
        }
        for (depth, n) in counts.into_iter().enumerate().filter(|(_, n)| *n != 0) {
            if depth == 0 {
                write!(out, "non delta: ")?;
            } else {
                write!(out, "chain length = {depth}: ")?;
            }
            writeln!(out, "{n} object{}", if n == 1 { "" } else { "s" })?;
        }
        Ok(())
    }

    pub fn read(&self, id: &ObjectId, budget: &mut usize) -> io::Result<Vec<u8>> {
        let i = self
            .entries
            .binary_search_by_key(id, |e| e.row.id)
            .map_err(|_| invalid("ID not present in pack index"))?;
        self.raw(i, budget)
    }

    fn raw(&self, i: usize, budget: &mut usize) -> io::Result<Vec<u8>> {
        let object = self.resolve(i, budget)?;
        let mut raw = format!("{} {}\0", object.kind, object.body.len()).into_bytes();
        raw.extend_from_slice(&object.body);
        Ok(raw)
    }

    fn resolve(&self, mut i: usize, budget: &mut usize) -> io::Result<Resolved> {
        // Resolve the chain before inflating. Keep only one materialized base
        // and one instruction stream, regardless of the depth or base order.
        let mut chain = Vec::new();
        while let Some(base) = self.entries[i].base {
            if chain.len() == MAX_DEPTH || chain.contains(&i) {
                return Err(invalid("cyclic or excessive pack delta chain"));
            }
            chain.push(i);
            i = base;
        }
        let depth = chain.len();
        let kind = kind_name(self.entries[i].kind);
        let mut body = Vec::new();
        loop {
            let entry = &self.entries[i];
            charge(budget, entry.size)?;
            let bytes = inflate(&self.data[entry.start..entry.end], entry.size)?;
            body = if entry.base.is_some() {
                delta::apply(&body, &bytes, budget)?
            } else {
                bytes
            };
            let header = format!("{kind} {}\0", body.len());
            let id = entry.row.id;
            let valid = match id.kind() {
                HashKind::Sha1 => matches_id::<Sha1>(id, &header, &body),
                HashKind::Sha256 => matches_id::<Sha256>(id, &header, &body),
            };
            if !valid {
                return Err(invalid("packed object does not match its indexed ID"));
            }
            let Some(next) = chain.pop() else {
                return Ok(Resolved { kind, depth, body });
            };
            i = next;
        }
    }
}
