//! A `link` indexes the *original* shared entries, not the shrinking result.
use super::*;
use rustix::fs::{open, OFlags};
use std::io::Read;

fn shared_bytes(repo: &Repository, id: ObjectId) -> io::Result<Vec<u8>> {
    let path = repo.git_dir().join(format!("sharedindex.{id}"));
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let fd = open(&path, flags, rustix::fs::Mode::empty())
        .map_err(|e| invalid(format!("cannot open sharedindex.{id}: {e}")))?;
    let mut file = File::from(fd);
    if !file.metadata()?.is_file() {
        return Err(invalid("shared index must be a regular file"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn shared(repo: &Repository, id: ObjectId) -> io::Result<Vec<Record>> {
    if repo.hash_kind().check(id)?.is_zero() {
        return Ok(Vec::new());
    }
    let bytes = shared_bytes(repo, id)?;
    // parse checks the contents against the trailer; also bind it to the link.
    let parsed = parse(repo.hash_kind(), &bytes)?;
    if parsed.sparse {
        return Err(invalid(directories::SPLIT_ERROR));
    }
    if parsed.checksum != id || parsed.link.is_some() {
        return Err(invalid("misnamed or nested shared index"));
    }
    validate_records(repo.hash_kind(), &parsed.records)?;
    Ok(parsed.records)
}

fn store_shared(repo: &Repository, records: &[Record], version: u32) -> io::Result<ObjectId> {
    let hash = repo.hash_kind();
    let bytes = encode_records(hash, records, &[], version)?;
    let id = hash.from_slice(&bytes[bytes.len() - hash.len()..])?;
    let mut temp = tempfile::NamedTempFile::new_in(repo.git_dir())?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    // Never overwrite a base: another open index may still refer to it.
    let path = repo.git_dir().join(format!("sharedindex.{id}"));
    if let Err(e) = temp.persist_noclobber(path) {
        if e.error.kind() != ErrorKind::AlreadyExists {
            return Err(e.error);
        }
        if shared_bytes(repo, id)? != bytes {
            return Err(invalid("existing shared index has unexpected contents"));
        }
    }
    Ok(id)
}

fn take<const N: usize>(input: &mut &[u8]) -> io::Result<[u8; N]> {
    let (bytes, rest) = input
        .split_first_chunk()
        .ok_or_else(|| invalid("truncated split index link"))?;
    *input = rest;
    Ok(*bytes)
}

/// Git's EWAH: a marker describes a fill of all-zero or all-one words,
/// then literal words. Bit 0 is the low bit of the first big-endian word.
#[derive(Default)]
struct Bitmap(Vec<u64>);

impl Bitmap {
    fn read(input: &mut &[u8], base_len: usize) -> io::Result<Self> {
        let bits = u32::from_be_bytes(take(input)?) as usize;
        let count = u32::from_be_bytes(take(input)?) as usize;
        if bits > base_len || count == 0 || count > input.len() / 8 {
            return Err(invalid("invalid split index bitmap size"));
        }
        // Bound expansion by the verified base, never by the encoded run alone.
        let limit = bits.div_ceil(64);
        let mut words = Vec::with_capacity(limit);
        let mut pos = 0;
        let mut last_marker = 0;
        while pos < count {
            last_marker = pos;
            let marker = u64::from_be_bytes(take(input)?);
            pos += 1;
            let run = (marker >> 1) as u32 as usize;
            let literals = (marker >> 33) as usize;
            if run > limit - words.len()
                || literals > limit - words.len() - run
                || literals > count - pos
                || (run == 0 && literals == 0 && (marker != 0 || count != 1))
            {
                return Err(invalid("invalid split index bitmap run"));
            }
            let fill = if marker & 1 == 0 { 0 } else { u64::MAX };
            words.resize(words.len() + run, fill);
            for _ in 0..literals {
                words.push(u64::from_be_bytes(take(input)?));
            }
            pos += literals;
        }
        if u32::from_be_bytes(take(input)?) as usize != last_marker
            || words.len() != limit
            || (!bits.is_multiple_of(64) && words[limit - 1] >> (bits % 64) != 0)
        {
            return Err(invalid("invalid split index bitmap end"));
        }
        Ok(Self(words))
    }

    fn contains(&self, bit: usize) -> bool {
        self.0
            .get(bit / 64)
            .is_some_and(|w| w & (1 << (bit % 64)) != 0)
    }

    // Writers visit base positions in increasing order.
    fn set(&mut self, bit: usize) {
        self.0.resize(bit / 64 + 1, 0);
        self.0[bit / 64] |= 1 << (bit % 64);
    }

    fn write(&self, out: &mut Vec<u8>) {
        // The base count fits u32; stop at the last set bit, as Git does.
        let mut words = self.0.as_slice();
        let bits = words
            .last()
            .map_or(0, |last| words.len() * 64 - last.leading_zeros() as usize);
        out.extend((bits as u32).to_be_bytes());
        let count_at = out.len();
        out.extend([0; 4]);
        let mut count = 0u32;
        // Even an empty bitmap has one (zero) marker and its position.
        loop {
            let marker_pos = count;
            let fill = words.first().copied().unwrap_or(0);
            let run = words
                .iter()
                .take_while(|&&w| w == fill && matches!(w, 0 | u64::MAX))
                .count();
            words = &words[run..];
            let literals = words
                .iter()
                .take_while(|&&w| !matches!(w, 0 | u64::MAX))
                .count();
            let marker =
                u64::from(fill == u64::MAX) | ((run as u64) << 1) | ((literals as u64) << 33);
            out.extend(marker.to_be_bytes());
            for word in &words[..literals] {
                out.extend(word.to_be_bytes());
            }
            count += 1 + literals as u32;
            words = &words[literals..];
            if words.is_empty() {
                out[count_at..count_at + 4].copy_from_slice(&count.to_be_bytes());
                out.extend(marker_pos.to_be_bytes());
                break;
            }
        }
    }
}

fn key(record: &Record) -> (&[u8], u8) {
    (&record.path, record.stage)
}

pub(super) fn expand(
    repo: &Repository,
    link: &[u8],
    mut delta: Vec<Record>,
) -> io::Result<(Vec<Record>, ObjectId)> {
    let hash = repo.hash_kind();
    let (raw, mut link) = link
        .split_at_checked(hash.len())
        .ok_or_else(|| invalid("truncated split index link"))?;
    let id = hash.from_slice(raw)?;
    if id.is_zero() && link.is_empty() {
        validate_records(hash, &delta)?;
        return Ok((delta, id));
    }
    let base = shared(repo, id)?;
    let delete = Bitmap::read(&mut link, base.len())?;
    let replace = Bitmap::read(&mut link, base.len())?;
    let n: usize = replace
        .0
        .iter()
        .map(|word| word.count_ones() as usize)
        .sum();
    if !link.is_empty() || n > delta.len() {
        return Err(invalid("bad split index link length or replacement count"));
    }
    let mut additions = delta.split_off(n).into_iter().peekable();
    let mut replacements = delta.into_iter();
    let mut result = Vec::with_capacity(base.len());
    for (i, mut record) in base.into_iter().enumerate() {
        if replace.contains(i) {
            let mut new = replacements.next().unwrap(); // counted above
            if delete.contains(i) || !new.path.is_empty() {
                return Err(invalid("invalid split index replacement"));
            }
            new.path = record.path;
            record = new;
        } else if delete.contains(i) {
            continue;
        }
        // Merge sorted additions without sorting away malformed input order.
        while let Some(new) = additions.next_if(|new| key(new) < key(&record)) {
            result.push(new);
        }
        result.push(record);
    }
    result.extend(additions);
    validate_records(hash, &result)?;
    Ok((result, id))
}

pub(super) fn encode_split(
    repo: &Repository,
    records: &[Record],
    base: Option<ObjectId>,
    version: u32,
) -> io::Result<Vec<u8>> {
    validate_records(repo.hash_kind(), records)?;
    let mut delete = Bitmap::default();
    let mut replace = Bitmap::default();
    let mut delta = Vec::new();
    let id = if let Some(id) = base {
        let mut new = records.iter().peekable();
        let mut additions = Vec::new();
        for (i, old) in shared(repo, id)?.into_iter().enumerate() {
            while let Some(record) = new.next_if(|r| key(r) < key(&old)) {
                additions.push(record.clone());
            }
            if let Some(record) = new.next_if(|r| key(r) == key(&old)) {
                if record != &old {
                    replace.set(i);
                    delta.push(Record {
                        path: Vec::new(),
                        ..*record
                    });
                }
            } else {
                delete.set(i);
            }
        }
        delta.extend(additions);
        delta.extend(new.cloned());
        id
    } else {
        store_shared(repo, records, version)?
    };
    let mut link = id.as_bytes().to_vec();
    delete.write(&mut link);
    replace.write(&mut link);
    encode_records(repo.hash_kind(), &delta, &[(b"link", &link)], version)
}
