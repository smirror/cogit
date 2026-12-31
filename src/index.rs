//! Git index v2/v3/v4. Separate physical records (stat, flags, stages) from the
//! logical stage-zero map used in commits and old operation journals.
use crate::object::tree::Mode;
use crate::object::{HashKind, ObjectId};
use crate::repository::Repository;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;

mod cache;
mod directories;
mod list;
mod names;
pub mod sparse;
mod split;
pub(crate) use cache::check_aliases;
pub use cache::{refresh, scan, write_tree, ScanStats, TreeStats};
pub use list::{list_stages, listing, ListFiles};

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
    fn flags(&self) -> (u16, u16) {
        let extra = if self.skip {
            SKIP
        } else if self.file.intent {
            INTENT_TO_ADD
        } else {
            0
        };
        let flags = self.path.len().min(0xfff) as u16
            | (u16::from(self.stage) << 12)
            | if extra == 0 { 0 } else { EXTENDED };
        (flags, extra)
    }

    fn empty_stat(mode: Mode) -> [u8; 40] {
        let mut stat = [0; 40];
        stat[24..28].copy_from_slice(&mode_bits(mode).to_be_bytes());
        stat
    }

    fn new(path: &[u8], file: Tracked, stage: u8) -> Self {
        Self {
            path: path.to_vec(),
            file,
            stat: Self::empty_stat(file.mode),
            stage,
            skip: false,
        }
    }
}
fn mode_bits(mode: Mode) -> u32 {
    match mode {
        Mode::Executable => 0o100755,
        Mode::File => 0o100644,
        Mode::Directory => 0o040000,
    }
}

struct Parsed {
    checksum: ObjectId,
    sparse: bool,
    version: u32,
    unknown_extension: bool,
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
                "unsafe repository path: {:?}; use a relative path without empty, dot or metadata components",
                String::from_utf8_lossy(path)
            )));
        }
    }
    Ok(())
}
fn validate_entry(hash: HashKind, path: &[u8], file: Tracked) -> io::Result<()> {
    validate_path(path)?;
    hash.check(file.id)?;
    if file.intent && file.id != crate::object::blob::Blob::new(Vec::new()).object_id_for(hash) {
        return Err(invalid("intent-to-add requires the empty blob ID"));
    }
    if file.mode == Mode::Directory || file.id.is_zero() {
        return Err(invalid("invalid index mode or null object ID"));
    }
    Ok(())
}
/// Validate a logical snapshot not yet bound to a repository.
pub fn validate(entries: &Snapshot) -> io::Result<()> {
    match entries.values().next() {
        Some(first) => validate_for(first.id.kind(), entries),
        None => Ok(()),
    }
}

pub fn validate_for(hash: HashKind, entries: &Snapshot) -> io::Result<()> {
    for (path, file) in entries {
        validate_entry(hash, path, *file)?;
        for (i, &b) in path.iter().enumerate() {
            if b == b'/' && entries.contains_key(&path[..i]) {
                return Err(invalid("file/directory conflict in index"));
            }
        }
    }
    Ok(())
}

fn validate_records(hash: HashKind, records: &[Record]) -> io::Result<()> {
    let mut prev: Option<&Record> = None;
    for r in records {
        validate_entry(hash, &r.path, r.file)?;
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
fn parse(hash: HashKind, bytes: &[u8]) -> io::Result<Parsed> {
    if bytes.len() < 12 + hash.len()
        || &bytes[..4] != b"DIRC"
        || !matches!(number(&bytes[4..]), 2..=4)
    {
        return Err(invalid("expected a Git index v2, v3 or v4 header"));
    }
    let version = number(&bytes[4..]);
    let (data, trailer) = bytes.split_at(bytes.len() - hash.len());
    // Git's index.skipHash writes a zero trailer. Still identify the payload
    // by its actual digest for compare-and-swap, receipts and split links.
    let checksum = hash.digest(data);
    if checksum.as_bytes() != trailer && trailer.iter().any(|&byte| byte != 0) {
        return Err(invalid("index checksum mismatch"));
    }
    let mut parsed = Parsed {
        checksum,
        version,
        sparse: false,
        unknown_extension: false,
        records: Vec::new(),
        link: None,
        tree: None,
    };
    let mut names = names::Names::new(version);
    let mut rest = &data[12..];
    let flags_at = 40 + hash.len();
    for _ in 0..number(&data[8..]) {
        if rest.len() < flags_at + 4 {
            return Err(invalid("truncated index entry"));
        }
        let mode = match number(&rest[24..]) {
            0o040000 => Mode::Directory,
            0o100644 => Mode::File,
            0o100755 => Mode::Executable,
            _ => return Err(invalid("unsupported index mode")),
        };
        let id = hash.from_slice(&rest[40..flags_at])?;
        let words = &rest[flags_at..];
        let flags = u16::from_be_bytes([words[0], words[1]]);
        let extended = flags & EXTENDED != 0;
        let extra = if extended {
            u16::from_be_bytes([words[2], words[3]])
        } else {
            0
        };
        if flags & 0x8000 != 0
            || (extended && (version == 2 || !matches!(extra, INTENT_TO_ADD | SKIP)))
        {
            return Err(invalid("unsupported index flags"));
        }
        let offset = flags_at + if extended { 4 } else { 2 };
        let previous = parsed.records.last().map_or(&[][..], |r| r.path.as_slice());
        let (path, size) = names.read(rest, offset, flags, previous)?;
        parsed.records.push(Record {
            path,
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
            b"sdir" if !parsed.sparse && payload.is_empty() => parsed.sparse = true,
            b"sdir" => return Err(invalid("duplicate or nonempty sdir extension")),
            b"TREE" if parsed.tree.is_none() => parsed.tree = Some(payload.to_vec()),
            b"link" if parsed.link.is_none() => parsed.link = Some(payload.to_vec()),
            b"TREE" => return Err(invalid("duplicate TREE extension")),
            _ if rest[0].is_ascii_uppercase() => parsed.unknown_extension = true,
            _ => return Err(invalid("unknown mandatory index extension")),
        }
        rest = &rest[end..];
    }
    if parsed.sparse && parsed.link.is_some() {
        return Err(invalid(directories::SPLIT_ERROR));
    }
    if !parsed.sparse
        && parsed
            .records
            .iter()
            .any(|r| r.file.mode == Mode::Directory)
    {
        return Err(invalid("sparse directory without sdir extension"));
    }
    if version == 3
        && parsed.link.is_none()
        && !parsed.records.iter().any(|r| r.file.intent || r.skip)
    {
        return Err(invalid("expected extended index entries"));
    }
    Ok(parsed)
}

fn encode_records(
    hash: HashKind,
    records: &[Record],
    extensions: &[(&[u8; 4], &[u8])],
    requested: u32,
) -> io::Result<Vec<u8>> {
    // Git chooses between 2 and 3 according to the actual extended flags.
    let version: u32 = if requested == 4 {
        4
    } else if records.iter().any(|r| r.file.intent || r.skip) {
        3
    } else {
        2
    };
    let mut out = b"DIRC".to_vec();
    out.extend(version.to_be_bytes());
    let count = u32::try_from(records.len()).map_err(|_| invalid("index too large"))?;
    out.extend(count.to_be_bytes());
    let mut names = names::Names::new(version);
    let mut previous: &[u8] = &[];
    for record in records {
        let start = out.len();
        out.extend(record.stat);
        out[start + 24..start + 28].copy_from_slice(&mode_bits(record.file.mode).to_be_bytes());
        out.extend(hash.check(record.file.id)?.as_bytes());
        let (flags, extra) = record.flags();
        out.extend(flags.to_be_bytes());
        if extra != 0 {
            out.extend(extra.to_be_bytes());
        }
        names.write(&mut out, start, &record.path, previous)?;
        previous = &record.path;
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
    out.extend(hash.digest(&out).as_bytes());
    Ok(out)
}
fn logical(records: Vec<Record>) -> io::Result<Snapshot> {
    if records.iter().any(|r| r.stage != 0) {
        return Err(invalid(
            "unmerged index; inspect 'cogit ls-files -u', then resolve or abort the operation first",
        ));
    }
    Ok(records.into_iter().map(|r| (r.path, r.file)).collect())
}
/// Decode a legacy SHA-1 snapshot. The index header does not declare a hash.
pub fn decode(bytes: &[u8]) -> io::Result<Snapshot> {
    decode_for(HashKind::Sha1, bytes)
}

/// Self-contained stage-zero snapshots used in journals are never overlays.
pub fn decode_for(hash: HashKind, bytes: &[u8]) -> io::Result<Snapshot> {
    let p = parse(hash, bytes)?;
    if p.sparse || p.link.is_some() || p.records.iter().any(|r| r.skip) {
        return Err(invalid("expected a standalone index snapshot"));
    }
    validate_records(hash, &p.records)?;
    logical(p.records)
}
/// Encode a legacy SHA-1 snapshot.
pub fn encode(entries: &Snapshot) -> io::Result<Vec<u8>> {
    encode_for(HashKind::Sha1, entries)
}

pub fn encode_for(hash: HashKind, entries: &Snapshot) -> io::Result<Vec<u8>> {
    validate_for(hash, entries)?;
    let records = entries
        .iter()
        .map(|(p, f)| Record::new(p, *f, 0))
        .collect::<Vec<_>>();
    encode_records(hash, &records, &[], 2)
}

#[derive(Default)]
struct Loaded {
    // `records` is always expanded. Some(empty) still means an sdir index.
    directories: Option<Vec<Record>>,
    version: u32,
    unknown_extension: bool,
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
        Self::from_bytes(repo, &bytes, stamp, false)
    }
    // Rewriting advances the index timestamp. Git may then trust an unchanged
    // stat tuple it previously considered racy, even for a same-size edit.
    // Compare whole seconds for Git builds without subsecond checks. Do this
    // before split-index delta generation so inherited entries are covered.
    fn load_for_write(repo: &Repository) -> io::Result<Self> {
        let mut state = Self::load(repo)?;
        let cutoff = state
            .stamp
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_secs());
        for record in &mut state.records {
            let mtime = u32::from_be_bytes(record.stat[8..12].try_into().unwrap());
            if !record.skip && !record.file.intent && u64::from(mtime) >= cutoff {
                record.stat = Record::empty_stat(record.file.mode);
            }
        }
        Ok(state)
    }
    fn from_bytes(
        repo: &Repository,
        bytes: &[u8],
        stamp: Option<std::time::SystemTime>,
        shared: bool,
    ) -> io::Result<Self> {
        let p = parse(repo.hash_kind(), bytes)?;
        if shared && p.sparse {
            return Err(invalid(directories::SPLIT_ERROR));
        }
        if shared && p.link.is_some() {
            return Err(invalid("nested shared index"));
        }
        let (records, base) = if let Some(link) = p.link {
            let (records, id) = split::expand(repo, &link, p.records)?;
            (records, Some(id))
        } else {
            (p.records, None)
        };
        let (records, directories) = if p.sparse {
            let (files, dirs) = directories::expand(repo, records)?;
            (files, Some(dirs))
        } else {
            (records, None)
        };
        validate_records(repo.hash_kind(), &records)?;
        Ok(Self {
            directories,
            version: p.version,
            unknown_extension: p.unknown_extension,
            records,
            base,
            stamp,
            checksum: Some(p.checksum),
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
    fn physical(&self) -> std::borrow::Cow<'_, [Record]> {
        match &self.directories {
            Some(dirs) if !dirs.is_empty() => directories::fold(&self.records, dirs).into(),
            _ => (&self.records[..]).into(),
        }
    }
    fn roots(&self) -> Vec<Tracked> {
        self.physical().iter().map(|r| r.file).collect()
    }
    fn serialise(&self, repo: &Repository) -> io::Result<Vec<u8>> {
        if self.base.is_some() {
            return split::encode_split(repo, &self.records, self.base, self.version);
        }
        let mut extensions: Vec<(&[u8; 4], &[u8])> = Vec::new();
        if let Some(tree) = &self.tree {
            extensions.push((b"TREE", tree));
        }
        if self.directories.is_some() {
            extensions.push((b"sdir", &[]));
        }
        encode_records(
            repo.hash_kind(),
            &self.physical(),
            &extensions,
            self.version,
        )
    }
}
/// Report the logical stage count but walk physical roots, including trees
/// that may be reachable only through an uncommitted sparse directory.
pub fn for_check(repo: &Repository) -> io::Result<(usize, Vec<Tracked>)> {
    let state = Loaded::load(repo)?;
    Ok((state.records.len(), state.roots()))
}

/// The collector must use the real entry decoder to locate extensions. An
/// optional extension can name additional roots (e.g. Git's resolve-undo).
pub(crate) fn for_collection(
    repo: &Repository,
    bytes: &[u8],
    shared: bool,
) -> io::Result<(Vec<Tracked>, Option<Vec<u8>>)> {
    let state = Loaded::from_bytes(repo, bytes, None, shared)?;
    if state.unknown_extension {
        return Err(invalid("unsupported index extension during GC"));
    }
    Ok((state.roots(), state.tree))
}

pub fn version(repo: &Repository) -> io::Result<u32> {
    Ok(Loaded::load(repo)?.version)
}

pub fn set_version(repo: &Repository, version: u32) -> io::Result<()> {
    if !(2..=4).contains(&version) {
        return Err(invalid("unsupported index version"));
    }
    let _guard = crate::workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let mut state = Loaded::load_for_write(repo)?;
    check_present(repo, &state)?;
    if state.unknown_extension {
        return Err(invalid("refusing to discard an unknown index extension"));
    }
    state.version = version;
    let bytes = state.serialise(repo)?;
    lock.commit(state.checksum, &bytes)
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
    validate_records(repo.hash_kind(), &state.records)?;
    state.tree = None;
    lock.commit(state.checksum, &state.serialise(repo)?)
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
        validate_for(self.repo.hash_kind(), entries)?;
        let mut state = Loaded::load_for_write(self.repo)?;
        if !state.matches(expected) {
            return Err(invalid("index changed; retry"));
        }
        state.tree = cache::invalidate(
            self.repo.hash_kind(),
            state.tree.as_deref(),
            expected,
            entries,
        );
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
    let state = Loaded::load_for_write(repo)?;
    check_present(repo, &state)?;
    if state.records.iter().any(|r| r.stage != 0) {
        return Err(invalid("unmerged index"));
    }
    if state.directories.is_some() {
        return if enabled {
            Err(invalid(directories::SPLIT_ERROR))
        } else {
            Ok(())
        };
    }
    let bytes = if enabled {
        split::encode_split(repo, &state.records, None, state.version)?
    } else {
        encode_records(repo.hash_kind(), &state.records, &[], state.version)?
    };
    lock.commit(state.checksum, &bytes)
}
