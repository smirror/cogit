//! Git index v2/v3. Separate physical records (stat, flags, stages) from the
//! logical stage-zero map used in commits and old operation journals.
use crate::object::tree::{quote_name, Mode};
use crate::object::ObjectId;
use crate::repository::Repository;
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;

mod cache;
pub mod sparse;
mod split;
pub use cache::{refresh, scan, write_tree, ScanStats, TreeStats};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tracked {
    pub mode: Mode,
    pub id: ObjectId,
    pub intent: bool,
}
const EXTENDED: u16 = 0x4000;
const INTENT_TO_ADD: u16 = 0x2000;
const SKIP: u16 = 0x4000;
pub type Snapshot = BTreeMap<Vec<u8>, Tracked>;
pub type Stages = BTreeMap<(Vec<u8>, u8), Tracked>;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Record {
    path: Vec<u8>,
    file: Tracked,
    stat: [u8; 40],
    skip: bool,
    stage: u8,
}
impl Record {
    fn new(path: &[u8], file: Tracked, stage: u8) -> Self {
        let mut stat = [0; 40];
        stat[24..28].copy_from_slice(&mode_bits(file.mode).to_be_bytes());
        Self {
            path: path.to_vec(),
            file,
            stat,
            stage,
            skip: false,
        }
    }
}
fn mode_bits(mode: Mode) -> u32 {
    if mode == Mode::Executable {
        0o100755
    } else {
        0o100644
    }
}

#[derive(Default)]
struct Parsed {
    records: Vec<Record>,
    link: Option<Vec<u8>>,
    tree: Option<Vec<u8>>,
}

pub(crate) fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg.into())
}

pub fn validate_path(path: &[u8]) -> io::Result<()> {
    for part in path.split(|&b| b == b'/') {
        if part.contains(&0) || crate::repository::reserved_component(part) {
            return Err(invalid(format!(
                "unsafe repository path: {:?}",
                String::from_utf8_lossy(path)
            )));
        }
    }
    Ok(())
}
fn validate_entry(path: &[u8], file: Tracked) -> io::Result<()> {
    validate_path(path)?;
    if file.intent && file.id != crate::object::blob::Blob::new(Vec::new()).object_id() {
        return Err(invalid("intent-to-add requires the empty blob ID"));
    }
    if file.mode == Mode::Directory || file.id.as_bytes() == &[0; 20] {
        return Err(invalid("invalid index mode or null object ID"));
    }
    Ok(())
}
pub fn validate(entries: &Snapshot) -> io::Result<()> {
    for (path, file) in entries {
        validate_entry(path, *file)?;
        for (i, &b) in path.iter().enumerate() {
            if b == b'/' && entries.contains_key(&path[..i]) {
                return Err(invalid("file/directory conflict in index"));
            }
        }
    }
    Ok(())
}

fn validate_records(records: &[Record]) -> io::Result<()> {
    let mut prev: Option<&Record> = None;
    for r in records {
        validate_entry(&r.path, r.file)?;
        if r.stage > 3 || (r.stage != 0 && (r.file.intent || r.skip)) || (r.file.intent && r.skip) {
            return Err(invalid("invalid index stage or extended flags"));
        }
        if let Some(p) = prev {
            if p.path > r.path || (p.path == r.path && (p.stage == 0 || p.stage >= r.stage)) {
                return Err(invalid("duplicate or unordered index path/stage"));
            }
        }
        for (pos, &byte) in r.path.iter().enumerate() {
            if byte == b'/' {
                let parent = &r.path[..pos];
                let i = records.partition_point(|e| e.path.as_slice() < parent);
                if records[i..]
                    .iter()
                    .take_while(|e| e.path == parent)
                    .any(|e| e.stage == 0 || r.stage == 0 || r.stage == e.stage)
                {
                    return Err(invalid("file/directory conflict in index"));
                }
            }
        }
        prev = Some(r);
    }
    Ok(())
}
fn number(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

// Split indexes may start with nameless replacements. Validate path order
// only after resolving their names against the shared base.
fn parse(bytes: &[u8]) -> io::Result<Parsed> {
    if bytes.len() < 32 || &bytes[..4] != b"DIRC" || !matches!(number(&bytes[4..]), 2 | 3) {
        return Err(invalid("expected a Git index v2 or v3 header"));
    }
    let version = number(&bytes[4..]);
    let (data, checksum) = bytes.split_at(bytes.len() - 20);
    if &Sha1::digest(data)[..] != checksum {
        return Err(invalid("index checksum mismatch"));
    }
    let mut parsed = Parsed::default();
    let mut rest = &data[12..];
    for _ in 0..number(&data[8..]) {
        if rest.len() < 64 {
            return Err(invalid("truncated index entry"));
        }
        let mode = match number(&rest[24..]) {
            0o100644 => Mode::File,
            0o100755 => Mode::Executable,
            _ => return Err(invalid("unsupported index mode")),
        };
        let id = ObjectId::from_bytes(rest[40..60].try_into().unwrap());
        let flags = u16::from_be_bytes([rest[60], rest[61]]);
        let extended = flags & EXTENDED != 0;
        let extra = if extended {
            u16::from_be_bytes([rest[62], rest[63]])
        } else {
            0
        };
        if flags & 0x8000 != 0
            || (extended && (version != 3 || !matches!(extra, INTENT_TO_ADD | SKIP)))
        {
            return Err(invalid("unsupported index flags"));
        }
        let offset = if extended { 64 } else { 62 };
        let len = rest[offset..]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| invalid("unterminated index path"))?;
        let size = (offset + len + 1).next_multiple_of(8);
        if len.min(0xfff) != usize::from(flags & 0x0fff)
            || size > rest.len()
            || rest[offset + len..size].iter().any(|&b| b != 0)
        {
            return Err(invalid("bad index path length or padding"));
        }
        parsed.records.push(Record {
            path: rest[offset..offset + len].to_vec(),
            stat: rest[..40].try_into().unwrap(),
            file: Tracked {
                mode,
                id,
                intent: extra == INTENT_TO_ADD,
            },
            skip: extra == SKIP,
            stage: ((flags >> 12) & 3) as u8,
        });
        rest = &rest[size..];
    }
    while !rest.is_empty() {
        if rest.len() < 8 {
            return Err(invalid("truncated index extension"));
        }
        let end = 8usize
            .checked_add(number(&rest[4..]) as usize)
            .ok_or_else(|| invalid("index extension overflow"))?;
        let payload = rest
            .get(8..end)
            .ok_or_else(|| invalid("truncated index extension"))?;
        match &rest[..4] {
            b"TREE" if parsed.tree.is_none() => parsed.tree = Some(payload.to_vec()),
            b"link" if parsed.link.is_none() => parsed.link = Some(payload.to_vec()),
            b"TREE" => return Err(invalid("duplicate TREE extension")),
            _ if rest[0].is_ascii_uppercase() => (),
            _ => return Err(invalid("unknown mandatory index extension")),
        }
        rest = &rest[end..];
    }
    if version == 3
        && parsed.link.is_none()
        && !parsed.records.iter().any(|r| r.file.intent || r.skip)
    {
        return Err(invalid("expected extended index entries"));
    }
    Ok(parsed)
}

fn encode_records(records: &[Record], extensions: &[(&[u8; 4], &[u8])]) -> io::Result<Vec<u8>> {
    let version: u32 = if records.iter().any(|r| r.file.intent || r.skip) {
        3
    } else {
        2
    };
    let mut out = b"DIRC".to_vec();
    out.extend(version.to_be_bytes());
    let count = u32::try_from(records.len()).map_err(|_| invalid("index too large"))?;
    out.extend(count.to_be_bytes());
    for record in records {
        let start = out.len();
        out.extend(record.stat);
        out[start + 24..start + 28].copy_from_slice(&mode_bits(record.file.mode).to_be_bytes());
        out.extend(record.file.id.as_bytes());
        let extra = if record.skip {
            SKIP
        } else if record.file.intent {
            INTENT_TO_ADD
        } else {
            0
        };
        let flags = record.path.len().min(0xfff) as u16
            | (u16::from(record.stage) << 12)
            | if extra == 0 { 0 } else { EXTENDED };
        out.extend(flags.to_be_bytes());
        if extra != 0 {
            out.extend(extra.to_be_bytes());
        }
        out.extend(&record.path);
        out.resize(start + (out.len() - start + 1).next_multiple_of(8), 0);
    }
    for (name, data) in extensions {
        out.extend(*name);
        out.extend(
            u32::try_from(data.len())
                .map_err(|_| invalid("extension too large"))?
                .to_be_bytes(),
        );
        out.extend(*data);
    }
    out.extend(Sha1::digest(&out));
    Ok(out)
}
fn logical(records: Vec<Record>) -> io::Result<Snapshot> {
    if records.iter().any(|r| r.stage != 0) {
        return Err(invalid(
            "unmerged index; resolve or abort the operation first",
        ));
    }
    Ok(records.into_iter().map(|r| (r.path, r.file)).collect())
}
/// Self-contained stage-zero snapshots used in journals are never overlays.
pub fn decode(bytes: &[u8]) -> io::Result<Snapshot> {
    let p = parse(bytes)?;
    if p.link.is_some() || p.records.iter().any(|r| r.skip) {
        return Err(invalid("expected a standalone index snapshot"));
    }
    validate_records(&p.records)?;
    logical(p.records)
}
pub fn encode(entries: &Snapshot) -> io::Result<Vec<u8>> {
    validate(entries)?;
    let records = entries
        .iter()
        .map(|(p, f)| Record::new(p, *f, 0))
        .collect::<Vec<_>>();
    encode_records(&records, &[])
}

#[derive(Default)]
struct Loaded {
    records: Vec<Record>,
    tree: Option<Vec<u8>>,
    base: Option<ObjectId>,
    stamp: Option<std::time::SystemTime>,
    checksum: Option<ObjectId>,
}
impl Loaded {
    fn load(repo: &Repository) -> io::Result<Self> {
        let path = repo.git_dir().join("index");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Ok(meta) if meta.is_file() => (),
            Ok(_) => return Err(invalid("index must be a regular file")),
            Err(e) => return Err(e),
        }
        let mut file = File::open(path)?;
        let stamp = file.metadata()?.modified().ok();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bytes)?;
        let p = parse(&bytes)?;
        let checksum = Some(ObjectId::from_bytes(
            bytes[bytes.len() - 20..].try_into().unwrap(),
        ));
        let (records, base) = if let Some(link) = p.link {
            let (records, id) = split::expand(repo, &link, p.records)?;
            (records, Some(id))
        } else {
            (p.records, None)
        };
        validate_records(&records)?;
        Ok(Self {
            records,
            base,
            stamp,
            checksum,
            tree: p.tree,
        })
    }
    fn matches(&self, index: &Snapshot) -> bool {
        self.records.len() == index.len()
            && self
                .records
                .iter()
                .zip(index)
                .all(|(r, (p, f))| r.stage == 0 && &r.path == p && r.file == *f)
    }
    fn serialise(&self, repo: &Repository) -> io::Result<Vec<u8>> {
        if self.base.is_some() {
            return split::encode_split(repo, &self.records, self.base);
        }
        match &self.tree {
            Some(t) => encode_records(&self.records, &[(b"TREE", t)]),
            None => encode_records(&self.records, &[]),
        }
    }
}
pub fn read(repo: &Repository) -> io::Result<Snapshot> {
    logical(Loaded::load(repo)?.records)
}
fn check_present(repo: &Repository, loaded: &Loaded) -> io::Result<()> {
    if loaded.checksum.is_none()
        && !crate::snapshot::from_tip(repo, repo.resolve_ref("HEAD")?.id)?.is_empty()
    {
        return Err(invalid("missing index; restore .cogit/index from a verified backup before changing tracked state"));
    }
    Ok(())
}
pub(crate) fn read_for_update(repo: &Repository) -> io::Result<Snapshot> {
    let index = Loaded::load(repo)?;
    check_present(repo, &index)?;
    logical(index.records)
}
pub fn skipped(repo: &Repository) -> io::Result<BTreeSet<Vec<u8>>> {
    Ok(Loaded::load(repo)?
        .records
        .into_iter()
        .filter(|r| r.skip)
        .map(|r| r.path)
        .collect())
}
fn stages(records: Vec<Record>) -> Stages {
    records
        .into_iter()
        .map(|r| ((r.path, r.stage), r.file))
        .collect()
}
pub fn read_stages(repo: &Repository) -> io::Result<Stages> {
    Ok(stages(Loaded::load(repo)?.records))
}
/// Caller holds the workspace guard. Never collapse conflicts into stage zero.
pub fn replace_stages(repo: &Repository, expected: &Stages, next: &Stages) -> io::Result<()> {
    let lock = IndexLock::acquire(repo)?;
    let mut state = Loaded::load(repo)?;
    check_present(repo, &state)?;
    if state.records.iter().any(|r| r.skip) {
        return Err(invalid("disable sparse checkout before merging"));
    }
    if stages(state.records) != *expected {
        return Err(invalid("index changed during resolution"));
    }
    state.records = next
        .iter()
        .map(|((p, s), f)| Record::new(p, *f, *s))
        .collect();
    validate_records(&state.records)?;
    state.tree = None;
    lock.commit(state.checksum, &state.serialise(repo)?)
}
pub fn list_stages(entries: &Stages, stage: bool, nul: bool) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    for ((path, n), file) in entries {
        if stage {
            write!(out, "{} {} {n}\t", file.mode.raw(), file.id)?;
        }
        if nul {
            out.extend(path);
            out.push(0);
        } else {
            quote_name(&mut out, path)?;
            out.push(b'\n');
        }
    }
    Ok(out)
}
pub fn listing(entries: &Snapshot, stage: bool, nul: bool) -> io::Result<Vec<u8>> {
    list_stages(
        &entries.iter().map(|(p, f)| ((p.clone(), 0), *f)).collect(),
        stage,
        nul,
    )
}

pub struct IndexLock<'a> {
    repo: &'a Repository,
    path: PathBuf,
    file: File,
    published: bool,
}
impl<'a> IndexLock<'a> {
    pub fn acquire(repo: &'a Repository) -> io::Result<Self> {
        let path = repo.git_dir().join("index.lock");
        let file = File::create_new(&path).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot lock index; check other writers: {e}"),
            )
        })?;
        Ok(Self {
            repo,
            path,
            file,
            published: false,
        })
    }
    fn commit(mut self, checksum: Option<ObjectId>, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)?;
        self.file.sync_all()?;
        if Loaded::load(self.repo)?.checksum != checksum {
            return Err(invalid("index changed; retry"));
        }
        fs::rename(&self.path, self.repo.git_dir().join("index"))?;
        self.published = true;
        Ok(())
    }
    pub fn publish(self, expected: &Snapshot, entries: &Snapshot) -> io::Result<()> {
        validate(entries)?;
        let mut state = Loaded::load(self.repo)?;
        if !state.matches(expected) {
            return Err(invalid("index changed; retry"));
        }
        state.tree = cache::invalidate(state.tree.as_deref(), expected, entries);
        let mut previous = state.records.into_iter().peekable();
        state.records = Vec::with_capacity(entries.len());
        for (path, file) in entries {
            while previous.peek().is_some_and(|r| &r.path < path) {
                if previous.next().unwrap().skip {
                    return Err(invalid("cannot remove a sparse entry"));
                }
            }
            let mut record = Record::new(path, *file, 0);
            if previous.peek().is_some_and(|r| &r.path == path) {
                let old = previous.next().unwrap();
                if old.file == *file {
                    record = old;
                } else if old.skip {
                    return Err(invalid("cannot change a sparse entry"));
                }
            }
            state.records.push(record);
        }
        if previous.any(|r| r.skip) {
            return Err(invalid("cannot remove a sparse entry"));
        }
        let bytes = state.serialise(self.repo)?;
        self.commit(state.checksum, &bytes)
    }
}
impl Drop for IndexLock<'_> {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn set_split(repo: &Repository, enabled: bool) -> io::Result<()> {
    let _guard = crate::workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let state = Loaded::load(repo)?;
    check_present(repo, &state)?;
    if state.records.iter().any(|r| r.stage != 0) {
        return Err(invalid("unmerged index"));
    }
    let bytes = if enabled {
        split::encode_split(repo, &state.records, None)?
    } else {
        encode_records(&state.records, &[])?
    };
    lock.commit(state.checksum, &bytes)
}
