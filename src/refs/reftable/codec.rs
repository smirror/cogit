//! gitformat-reftable: unaligned v1 (SHA-1) or v2 (SHA-256) with optional indexes.
//! Scan all blocks on input (including Git's aligned blocks and object index).
//! Offsets in a first block include the file header; log lengths are inflated.
use super::*;
use crate::offset;
use flate2::{write::ZlibEncoder, Compression, Crc, Decompress, FlushDecompress, Status};

const BASE_HEADER: usize = 24;
const SHA256_ID: &[u8] = b"s256";
const MAX_BLOCK: usize = 0xff_ffff;

fn bad() -> io::Error {
    invalid("invalid or unsupported reftable block, index or footer")
}

fn crc(bytes: &[u8]) -> [u8; 4] {
    let mut crc = Crc::new();
    crc.update(bytes);
    crc.sum().to_be_bytes()
}

fn take<'a>(input: &mut &'a [u8], len: usize) -> io::Result<&'a [u8]> {
    input.split_off(..len).ok_or_else(bad)
}

fn array<const N: usize>(input: &mut &[u8]) -> io::Result<[u8; N]> {
    Ok(take(input, N)?.try_into().unwrap())
}

fn text(bytes: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| bad())
}

fn string(input: &mut &[u8]) -> io::Result<String> {
    let n = offset::read(input)?;
    Ok(text(take(input, n)?)?.to_owned())
}

fn u24(bytes: &[u8]) -> usize {
    u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]) as usize
}

// Git can keep root pseudorefs (for example ORIG_HEAD after reset) in
// the same stack. Preserve those records without exposing filesystem paths.
fn record_name(name: &str) -> io::Result<()> {
    if name.len() <= MAX_REF_BYTES as usize
        && (name.ends_with("_HEAD") || matches!(name, "AUTO_MERGE" | "BISECT_EXPECTED_REV"))
        && name.bytes().all(|c| c.is_ascii_uppercase() || c == b'_')
    {
        return Ok(());
    }
    validate(name)
}

fn oid(input: &mut &[u8], hash: HashKind) -> io::Result<ObjectId> {
    hash.from_slice(take(input, hash.len())?)
}

fn ref_record(input: &mut &[u8], kind: usize, hash: HashKind) -> io::Result<Option<Value>> {
    Ok(match kind {
        0 => None,
        1 | 2 => {
            let id = oid(input, hash)?;
            let peeled = if kind == 2 {
                Some(oid(input, hash)?)
            } else {
                None
            };
            if id.is_zero() || peeled.is_some_and(|id| id.is_zero()) {
                return Err(bad());
            }
            Some(Value::Direct(id, peeled))
        }
        3 => {
            let target = string(input)?;
            validate(&target)?;
            if target == "HEAD" {
                return Err(bad());
            }
            Some(Value::Symbolic(target))
        }
        _ => return Err(bad()),
    })
}

fn log_record(input: &mut &[u8], kind: usize, hash: HashKind) -> io::Result<Option<Log>> {
    match kind {
        0 => Ok(None),
        1 => {
            let log = Log {
                old: oid(input, hash)?,
                new: oid(input, hash)?,
                name: string(input)?,
                email: string(input)?,
                seconds: offset::read(input)?,
                zone: i16::from_be_bytes(array(input)?),
                message: string(input)?,
            };
            if log.zone.unsigned_abs() >= 24 * 60
                || log.name.contains(['\0', '\n', '\r', '\t'])
                || log.email.contains(['\0', '\n', '\r', '\t'])
                || log.message.contains('\0')
            {
                return Err(bad());
            }
            Ok(Some(log))
        }
        _ => Err(bad()),
    }
}

struct Decoder<'a> {
    records: &'a mut Records,
    min: u64,
    max: u64,
    object_prefix: usize,
    // Index entries must point backwards at blocks with matching final keys.
    blocks: BTreeMap<usize, (u8, Vec<u8>)>,
    last: Vec<u8>,
    budget: &'a mut usize,
}

impl Decoder<'_> {
    fn record(
        &mut self,
        section: u8,
        key: &[u8],
        kind: usize,
        input: &mut &[u8],
    ) -> io::Result<()> {
        match section {
            b'r' => {
                let name = text(key)?;
                record_name(name)?;
                let index = self
                    .min
                    .checked_add(offset::read(input)? as u64)
                    .ok_or_else(bad)?;
                if index > self.max {
                    return Err(bad());
                }
                self.records.refs.insert(
                    name.into(),
                    (index, ref_record(input, kind, self.records.hash)?),
                );
            }
            b'g' => {
                let (name, mut suffix) = key.split_at(key.len().checked_sub(9).ok_or_else(bad)?);
                let name = text(name)?;
                record_name(name)?;
                if take(&mut suffix, 1)? != [0] {
                    return Err(bad());
                }
                let index = !u64::from_be_bytes(array(&mut suffix)?);
                // Tombstones (and copied branch logs) may refer to older tables.
                if index > self.max {
                    return Err(bad());
                }
                self.records.logs.insert(
                    (name.into(), Reverse(index)),
                    log_record(input, kind, self.records.hash)?,
                );
            }
            b'o' => {
                if key.len() != self.object_prefix {
                    return Err(bad());
                }
                let count = if kind == 0 {
                    offset::read(input)?
                } else {
                    kind
                };
                let mut pos = 0usize;
                for _ in 0..count {
                    pos = pos.checked_add(offset::read(input)?).ok_or_else(bad)?;
                    if !matches!(self.blocks.get(&pos), Some((b'r', _))) {
                        return Err(bad());
                    }
                }
            }
            b'i' => {
                let pos = offset::read(input)?;
                if kind != 0 || !self.blocks.get(&pos).is_some_and(|(_, last)| last == key) {
                    return Err(bad());
                }
            }
            _ => return Err(bad()),
        }
        Ok(())
    }

    fn block(&mut self, pos: usize, section: u8, block: &[u8], start: usize) -> io::Result<()> {
        let count = u16::from_be_bytes(block[block.len() - 2..].try_into().unwrap()) as usize;
        let end = block.len().checked_sub(2 + 3 * count).ok_or_else(bad)?;
        if count == 0 || start >= end {
            return Err(bad());
        }
        let mut restarts = block[end..block.len() - 2]
            .as_chunks::<3>()
            .0
            .iter()
            .map(|offset| u24(offset))
            .peekable();
        if restarts.peek() != Some(&start) {
            return Err(bad());
        }
        let mut input = &block[start..end];
        let mut prev = Vec::new();
        while !input.is_empty() {
            let here = end - input.len();
            let prefix = offset::read(&mut input)?;
            let extra = offset::read(&mut input)?;
            if restarts.peek() == Some(&here) {
                restarts.next();
                if prefix != 0 {
                    return Err(bad());
                }
            }
            let len = prefix.checked_add(extra >> 3).ok_or_else(bad)?;
            if len > MAX_REF_BYTES as usize + 9 {
                return Err(bad());
            }
            *self.budget = self.budget.checked_sub(len + 64).ok_or_else(bad)?;
            let mut key = prev.get(..prefix).ok_or_else(bad)?.to_vec();
            key.extend_from_slice(take(&mut input, extra >> 3)?);
            if key <= prev || (section != b'i' && key <= self.last) {
                return Err(bad());
            }
            self.record(section, &key, extra & 7, &mut input)?;
            prev = key;
        }
        if restarts.next().is_some() {
            return Err(bad());
        }
        self.last.clone_from(&prev);
        self.blocks.insert(pos, (section, prev));
        Ok(())
    }
}

pub(super) fn decode(
    bytes: &[u8],
    records: &mut Records,
    budget: &mut usize,
) -> io::Result<(u64, u64)> {
    let hash = records.hash;
    let header_len = match hash {
        HashKind::Sha1 => BASE_HEADER,
        HashKind::Sha256 => BASE_HEADER + SHA256_ID.len(),
    };
    let footer_len = header_len + 44;
    if bytes.len() < header_len + footer_len || &bytes[..4] != b"REFT" || bytes[4] != hash.version()
    {
        return Err(bad());
    }
    let (body, footer) = bytes.split_at(bytes.len() - footer_len);
    if body[..header_len] != footer[..header_len]
        || crc(&footer[..footer_len - 4]) != footer[footer_len - 4..]
    {
        return Err(bad());
    }
    let alignment = u24(&body[5..8]);
    let mut fields = &footer[8..];
    let min = u64::from_be_bytes(array(&mut fields)?);
    let max = u64::from_be_bytes(array(&mut fields)?);
    if hash == HashKind::Sha256 && take(&mut fields, SHA256_ID.len())? != SHA256_ID {
        return Err(bad());
    }
    let mut offsets = [0; 5];
    for pos in &mut offsets {
        *pos = usize::try_from(u64::from_be_bytes(array(&mut fields)?)).map_err(|_| bad())?;
    }
    let object_prefix = offsets[1] & 31;
    offsets[1] >>= 5;
    if min > max || object_prefix > hash.len() || (offsets[1] == 0) != (object_prefix == 0) {
        return Err(bad());
    }
    let mut decoder = Decoder {
        records,
        min,
        max,
        object_prefix,
        blocks: BTreeMap::new(),
        last: Vec::new(),
        budget,
    };
    let mut phase = 0;
    let mut indexes = [false; 3];
    let mut pos = 0;
    while pos < body.len() {
        let start = if pos == 0 { header_len + 4 } else { 4 };
        let raw = &body[pos..];
        let header = raw.get(start - 4..start).ok_or_else(bad)?;
        let section = header[0];
        let len = u24(&header[1..]);
        if len < start + 5 {
            return Err(bad());
        }
        *decoder.budget = decoder.budget.checked_sub(len).ok_or_else(bad)?;
        let next = match section {
            b'r' => 0,
            b'o' => 2,
            b'g' => 4,
            b'i' if pos != 0 => phase | 1,
            _ => return Err(bad()),
        };
        if next < phase || (next != phase && next % 2 == 0 && offsets[next - 1] != pos) {
            return Err(bad());
        }
        if next != phase {
            decoder.last.clear();
        }
        phase = next;
        if section == b'i' {
            indexes[phase / 2] = true;
        }
        if section == b'g' {
            // Require an actual stream end (including Adler-32). A Read
            // adapter can otherwise report EOF on a truncated final stream.
            let mut inflated = vec![0; len + 1];
            let mut z = Decompress::new(true);
            let status = z
                .decompress(
                    &raw[start..],
                    &mut inflated[start..],
                    FlushDecompress::Finish,
                )
                .map_err(|_| bad())?;
            if status != Status::StreamEnd || z.total_out() as usize != len - start {
                return Err(bad());
            }
            decoder.block(pos, section, &inflated[..len], start)?;
            pos += start + z.total_in() as usize;
        } else {
            decoder.block(pos, section, raw.get(..len).ok_or_else(bad)?, start)?;
            pos += len;
            if body.get(pos) == Some(&0) {
                if alignment == 0 || len > alignment {
                    return Err(bad());
                }
                let end = pos + alignment - len;
                if body.get(pos..end).ok_or_else(bad)?.iter().any(|&b| b != 0) {
                    return Err(bad());
                }
                pos = end;
            }
        }
    }
    for (has_index, offset) in indexes
        .into_iter()
        .zip([offsets[0], offsets[2], offsets[4]])
    {
        if has_index != (offset != 0) {
            return Err(bad());
        }
    }
    for (offset, kind) in offsets.into_iter().zip(b"ioigi") {
        if offset != 0 && !decoder.blocks.get(&offset).is_some_and(|(k, _)| k == kind) {
            return Err(bad());
        }
    }
    Ok((min, max))
}

fn put_string(out: &mut Vec<u8>, s: &str) {
    offset::write(out, s.len());
    out.extend_from_slice(s.as_bytes());
}

// A restart at every record avoids dependencies between adjacent entries.
// Bound index size too: never truncate an offset or a restart count.
struct Block {
    header: usize,
    data: Vec<u8>,
    restarts: Vec<u8>,
    last: Vec<u8>,
}

impl Block {
    fn new(section: u8, header: usize) -> Self {
        let mut data = vec![0; header];
        data.extend([section, 0, 0, 0]);
        Self {
            header,
            data,
            restarts: Vec::new(),
            last: Vec::new(),
        }
    }
    fn add(&mut self, key: Vec<u8>, kind: usize, value: &[u8]) -> io::Result<()> {
        let pos = self.data.len();
        self.restarts
            .extend_from_slice(&(pos as u32).to_be_bytes()[1..]);
        self.data.push(0);
        offset::write(&mut self.data, key.len() * 8 + kind);
        self.data.extend_from_slice(&key);
        self.last = key;
        self.data.extend_from_slice(value);
        if self.data.len() + self.restarts.len() + 2 > MAX_BLOCK
            || self.restarts.len() / 3 > u16::MAX as usize
        {
            return Err(bad());
        }
        Ok(())
    }
    fn finish(mut self, out: &mut Vec<u8>) -> io::Result<Vec<u8>> {
        let header = self.header;
        self.data.extend_from_slice(&self.restarts);
        self.data
            .extend_from_slice(&((self.restarts.len() / 3) as u16).to_be_bytes());
        let len = self.data.len() as u32;
        out.push(self.data[header]);
        out.extend_from_slice(&len.to_be_bytes()[1..]);
        if self.data[header] == b'g' {
            let mut z = ZlibEncoder::new(out, Compression::default());
            z.write_all(&self.data[header + 4..])?;
            z.finish()?;
        } else {
            out.extend_from_slice(&self.data[header + 4..]);
        }
        Ok(self.last)
    }
}

fn section(
    out: &mut Vec<u8>,
    header_len: usize,
    kind: u8,
    entries: impl Iterator<Item = io::Result<(Vec<u8>, usize, Vec<u8>)>>,
) -> io::Result<u64> {
    let header = if out.len() == header_len {
        header_len
    } else {
        0
    };
    let mut block = Block::new(kind, header);
    let mut index = Block::new(b'i', 0);
    let mut entries = entries.peekable();
    while let Some(entry) = entries.next() {
        let (key, typ, value) = entry?;
        block.add(key, typ, &value)?;
        if entries.peek().is_none() || block.data.len() + block.restarts.len() >= 8192 {
            let pos = out.len() - block.header;
            let last = block.finish(out)?;
            let mut encoded = Vec::new();
            offset::write(&mut encoded, pos);
            index.add(last, 0, &encoded)?;
            block = Block::new(kind, 0);
        }
    }
    if index.restarts.len() <= 3 {
        return Ok(0);
    }
    let pos = out.len() as u64;
    index.finish(out)?;
    Ok(pos)
}

pub(super) fn encode(records: &Records, min: u64, max: u64) -> io::Result<Vec<u8>> {
    let hash = records.hash;
    let mut out = b"REFT".to_vec();
    out.extend([hash.version(), 0, 0, 0]);
    out.extend_from_slice(&min.to_be_bytes());
    out.extend_from_slice(&max.to_be_bytes());
    if hash == HashKind::Sha256 {
        out.extend_from_slice(SHA256_ID);
    }
    let header_len = out.len();
    let refs = section(
        &mut out,
        header_len,
        b'r',
        records.refs.iter().map(|(name, (index, value))| {
            let mut raw = Vec::new();
            offset::write(&mut raw, (index - min) as usize);
            let typ = match value {
                None => 0,
                Some(Value::Direct(id, peeled)) => {
                    raw.extend_from_slice(hash.check(*id)?.as_bytes());
                    if let Some(id) = peeled {
                        raw.extend_from_slice(hash.check(*id)?.as_bytes());
                        2
                    } else {
                        1
                    }
                }
                Some(Value::Symbolic(target)) => {
                    put_string(&mut raw, target);
                    3
                }
            };
            Ok((name.as_bytes().to_vec(), typ, raw))
        }),
    )?;
    let log_start = if records.logs.is_empty() || out.len() == header_len {
        0
    } else {
        out.len() as u64
    };
    let logs = section(
        &mut out,
        header_len,
        b'g',
        records.logs.iter().map(|((name, Reverse(index)), value)| {
            let mut key = name.as_bytes().to_vec();
            key.push(0);
            key.extend_from_slice(&(!index).to_be_bytes());
            let mut raw = Vec::new();
            if let Some(log) = value {
                raw.extend_from_slice(hash.check(log.old)?.as_bytes());
                raw.extend_from_slice(hash.check(log.new)?.as_bytes());
                put_string(&mut raw, &log.name);
                put_string(&mut raw, &log.email);
                offset::write(&mut raw, log.seconds);
                raw.extend_from_slice(&log.zone.to_be_bytes());
                put_string(&mut raw, &log.message);
            }
            Ok((key, usize::from(value.is_some()), raw))
        }),
    )?;
    let footer = out.len();
    out.extend_from_within(..header_len);
    for field in [refs, 0, 0, log_start, logs] {
        out.extend_from_slice(&field.to_be_bytes());
    }
    out.extend_from_slice(&crc(&out[footer..]));
    Ok(out)
}
