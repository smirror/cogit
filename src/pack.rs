//! Non-thin Git packs. The index is an accelerator, never evidence that an
//! object is correct: verify the pack and resolve IDs from canonical bytes.
mod cache;
mod delta;
mod index;
pub mod midx;
mod read;
pub(crate) mod wire;
mod write;

use crate::object::store::{require_directory, MAX_OBJECT_SIZE};
use crate::object::{HashKind, Object, ObjectId};
use crate::repository::Repository;
pub(crate) use cache::Cache;
use read::Pack;
use rustix::fs::{open, Mode, OFlags};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

const MAX_SIZE: usize = MAX_OBJECT_SIZE as usize;
const MAX_PAIRS: usize = 1024;
const MAX_COUNT: usize = 500_000;
const MAX_PACK: usize = 256 * 1024 * 1024;
const MAX_WORK: usize = 2 * 1024 * 1024 * 1024;

fn invalid(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

fn charge(budget: &mut usize, bytes: usize) -> io::Result<()> {
    *budget = budget
        .checked_sub(bytes)
        .ok_or_else(|| invalid("pack expansion limit exceeded"))?;
    Ok(())
}

fn crc(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

fn byte(input: &mut &[u8]) -> io::Result<u8> {
    input
        .split_off_first()
        .copied()
        .ok_or_else(|| invalid("truncated pack entry"))
}

const KINDS: [&str; 4] = ["commit", "tree", "blob", "tag"];

fn kind_name(kind: u8) -> &'static str {
    KINDS[kind as usize - 1]
}

pub(crate) fn split_raw(raw: &[u8]) -> io::Result<(u8, &[u8])> {
    let end = raw
        .iter()
        .take(128)
        .position(|&b| b == 0)
        .ok_or_else(|| invalid("missing object header NUL"))?;
    let body = &raw[end + 1..];
    let mut parts = raw[..end].splitn(2, |&b| b == b' ');
    let name = parts.next().unwrap();
    let kind = KINDS
        .iter()
        .position(|s| s.as_bytes() == name)
        .ok_or_else(|| invalid("unsupported Git object type"))?;
    if body.len() > MAX_SIZE || parts.next() != Some(body.len().to_string().as_bytes()) {
        return Err(invalid("invalid object size or non-canonical header"));
    }
    Ok((kind as u8 + 1, body))
}

fn read_file(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = File::from(open(path, flags, Mode::empty())?);
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(invalid("invalid or excessive pack file"));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(invalid("pack file changed during read"));
    }
    Ok(bytes)
}

// Treat a missing pair member as corruption, not evidence of a missing ID.
fn indexes(root: &Path) -> io::Result<BTreeSet<PathBuf>> {
    let mut indexes = BTreeSet::new();
    let mut packs = BTreeSet::new();
    let dir = root.join("pack");
    if let Err(e) = require_directory(root).and_then(|_| require_directory(&dir)) {
        return if e.kind() == ErrorKind::NotFound {
            Ok(indexes)
        } else {
            Err(e)
        };
    }
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        // An optional MIDX (even a dangling symlink) is not a pack pair.
        if item.file_name() == midx::NAME {
            continue;
        }
        let ty = item.file_type()?;
        if ty.is_symlink() {
            return Err(invalid("symlink in pack directory"));
        }
        let set = match path.extension().and_then(|s| s.to_str()) {
            Some("pack") => &mut packs,
            Some("idx") => &mut indexes,
            _ => continue,
        };
        if !ty.is_file() || set.len() >= MAX_PAIRS {
            return Err(invalid("invalid or excessive pack files"));
        }
        set.insert(path.with_extension("idx"));
    }
    if indexes != packs {
        return Err(invalid("missing pack or index file"));
    }
    Ok(indexes)
}

fn read_index(path: &Path, kind: HashKind) -> io::Result<(Vec<index::Row>, ObjectId)> {
    index::decode(&read_file(path, index::limit(kind))?, kind)
}

fn load(path: &Path, kind: HashKind) -> io::Result<Pack> {
    let (rows, hash) = read_index(path, kind)?;
    Pack::parse(
        read_file(&path.with_extension("pack"), MAX_PACK)?,
        &rows,
        hash,
    )
}

pub(crate) fn read(root: &Path, id: &ObjectId, cache: &Cache) -> io::Result<Vec<u8>> {
    if let Some((path, offset)) = cache.midx.locate(root, id) {
        // Any failure is a stale hint. The scan below reports real damage.
        if let Ok(Some(pack)) = cache.find(&path, id) {
            if let Ok(raw) = pack.read_at(id, offset) {
                return Ok(raw);
            }
        }
    }
    for path in indexes(root)? {
        if let Some(pack) = cache.find(&path, id)? {
            let mut budget = MAX_WORK;
            return pack.read(id, &mut budget);
        }
    }
    Err(io::Error::new(
        ErrorKind::NotFound,
        format!("missing object {id}; check the full ID"),
    ))
}

/// Verify the selected pairs without falling back to loose objects. Buffer
/// the report until even the last chain has passed all size and ID checks.
pub fn verify_pack(repo: &Repository, index: Option<&Path>, verbose: bool) -> io::Result<Vec<u8>> {
    let root = repo.git_dir().join("objects");
    let mut paths = indexes(&root)?;
    if let Some(path) = index {
        if !matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("idx" | "pack")
        ) {
            return Err(invalid("expected a .idx or .pack path"));
        }
        // Read only a discovered pair. Never follow a supplied file symlink.
        let requested = std::path::absolute(path)?.with_extension("idx");
        let dir = requested.parent().unwrap().canonicalize()?;
        let selected = dir.join(requested.file_name().unwrap());
        if !paths.contains(&selected) {
            return Err(invalid(
                "pack not found under this repository's objects/pack",
            ));
        }
        paths = BTreeSet::from([selected]);
    }
    if paths.is_empty() {
        return Err(invalid("no local packs; create one with cogit pack"));
    }
    let mut out = Vec::new();
    let mut budget = MAX_WORK;
    let mut remaining = MAX_COUNT;
    for path in paths {
        let pack = load(&path, repo.hash_kind())?;
        remaining = remaining
            .checked_sub(pack.ids().count())
            .ok_or_else(|| invalid("too many packed objects"))?;
        if verbose {
            pack.report(&mut budget, &mut out)?;
            let label = index.unwrap_or(&path).with_extension("pack");
            writeln!(out, "{}: ok", label.display())?;
        } else {
            pack.verify(&mut budget)?;
        }
    }
    Ok(out)
}

/// Verify every packed copy, including objects also present loose or in other packs.
pub fn packed_ids(repo: &Repository) -> io::Result<BTreeSet<ObjectId>> {
    each_pack(repo, |pack, budget| pack.verify(budget))
}

/// Like `packed_ids`, but hand over every verified copy instead of its ID.
pub(crate) fn visit(repo: &Repository, mut add: impl FnMut(ObjectId, Object)) -> io::Result<()> {
    each_pack(repo, |pack, budget| {
        for id in pack.ids() {
            add(id, Object::decode(pack.read(&id, budget)?, id.kind())?);
        }
        Ok(())
    })
    .map(drop)
}

fn each_pack(
    repo: &Repository,
    mut verify: impl FnMut(&Pack, &mut usize) -> io::Result<()>,
) -> io::Result<BTreeSet<ObjectId>> {
    let mut ids = BTreeSet::new();
    let mut budget = MAX_WORK;
    for path in indexes(&repo.git_dir().join("objects"))? {
        let pack = load(&path, repo.hash_kind())?;
        verify(&pack, &mut budget)?;
        ids.extend(pack.ids());
        if ids.len() > MAX_COUNT {
            return Err(invalid("too many packed objects"));
        }
    }
    Ok(ids)
}

/// Enumerate canonical loose paths. Read each selected object before trusting its bytes.
pub fn loose_ids(repo: &Repository) -> io::Result<BTreeSet<ObjectId>> {
    let root = repo.git_dir().join("objects");
    require_directory(&root)?;
    let mut ids = BTreeSet::new();
    for dir in fs::read_dir(root)? {
        let dir = dir?;
        let prefix = dir.file_name();
        let prefix = prefix.as_encoded_bytes();
        if prefix.len() != 2 || !prefix.iter().all(u8::is_ascii_hexdigit) {
            continue;
        }
        if !dir.file_type()?.is_dir() {
            return Err(invalid("invalid loose object directory"));
        }
        for file in fs::read_dir(dir.path())? {
            let file = file?;
            let name = file.file_name();
            let suffix = name.as_encoded_bytes();
            // Ignore unrelated files, but never silently omit a loose ID of
            // the other supported width from a maintenance inventory.
            if ![HashKind::Sha1, HashKind::Sha256]
                .iter()
                .any(|hash| suffix.len() + 2 == hash.hex_len())
            {
                continue;
            }
            let hex = [prefix, suffix].concat();
            if !file.file_type()?.is_file() || hex.iter().any(u8::is_ascii_uppercase) {
                return Err(invalid("invalid loose object path"));
            }
            let hex = std::str::from_utf8(&hex).map_err(|_| invalid("invalid loose object ID"))?;
            ids.insert(repo.hash_kind().parse(hex)?);
            if ids.len() > MAX_COUNT {
                return Err(invalid("too many loose objects"));
            }
        }
    }
    Ok(ids)
}

fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temp = NamedTempFile::new_in(path.parent().unwrap())?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
            if read_file(path, bytes.len())? == bytes {
                Ok(())
            } else {
                Err(invalid("existing pack file differs from requested bytes"))
            }
        }
        Err(e) => Err(e.error),
    }
}

/// Write precisely `ids` as a self-contained pair; return the `pack-<id>` suffix.
/// The caller holds the workspace guard and owns any later pruning policy.
pub fn repack(repo: &Repository, ids: &BTreeSet<ObjectId>) -> io::Result<ObjectId> {
    write_pair(repo, ids, true)
}

// GC refreshes the private index only after removing superseded pairs.
pub(crate) fn write_pair(
    repo: &Repository,
    ids: &BTreeSet<ObjectId>,
    refresh: bool,
) -> io::Result<ObjectId> {
    if ids.len() > MAX_COUNT {
        return Err(invalid("too many objects to pack"));
    }
    let root = repo.git_dir().join("objects");
    require_directory(&root)?;
    let paths = indexes(&root)?;
    let store = repo.objects();
    let kind = repo.hash_kind();
    let mut writer = write::Writer::new(ids.len(), kind);
    let mut missing = BTreeSet::new();
    let mut budget = MAX_WORK;
    for &id in ids {
        kind.check(id)?;
        match store.read_loose_raw(&id) {
            Ok(raw) => {
                charge(&mut budget, raw.len())?;
                writer.add(id, &raw)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                missing.insert(id);
            }
            Err(e) => return Err(e),
        }
    }
    // Load each source pack at most once. No source pack is needed to unpack
    // the result: even an omitted delta base is resolved here, before writing.
    for path in &paths {
        if missing.is_empty() {
            break;
        }
        let pack = load(path, kind)?;
        for id in pack.ids() {
            if missing.remove(&id) {
                writer.add(id, &pack.read(&id, &mut budget)?)?;
            }
        }
    }
    if let Some(id) = missing.first() {
        return Err(io::Error::new(
            ErrorKind::NotFound,
            format!("missing object {id}"),
        ));
    }
    let (id, data, index) = writer.finish();
    // Before publication prove the replacement is self-contained, has exactly
    // the requested IDs and fits the same expansion budget as the reader.
    let (rows, hash) = index::decode(&index, kind)?;
    let pack = Pack::parse(data, &rows, hash)?;
    if !pack.ids().eq(ids.iter().copied()) {
        return Err(invalid("repacked IDs differ from requested set"));
    }
    let mut output_budget = MAX_WORK;
    pack.verify(&mut output_budget)?;
    let dir = root.join("pack");
    let path = dir.join(format!("pack-{id}.pack"));
    if paths.len() >= MAX_PAIRS && !paths.contains(&path.with_extension("idx")) {
        return Err(invalid("too many pack files"));
    }
    match fs::create_dir(&dir) {
        Ok(()) => File::open(&root)?.sync_all()?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => require_directory(&dir)?,
        Err(e) => return Err(e),
    }
    let lock = midx::Lock::acquire(&root, kind)?;
    let update = refresh && lock.refresh_needed(&root)?;
    publish(&path, &pack.data)?;
    publish(&path.with_extension("idx"), &index)?;
    File::open(&dir)?.sync_all()?;
    if update {
        drop(pack);
        lock.rebuild(&root)?;
    }
    Ok(id)
}

/// Add a pack of all local objects without deleting loose objects or old packs.
pub fn run(repo: &Repository) -> io::Result<Vec<u8>> {
    let _guard = crate::workspace::guard(repo, false)?;
    let mut ids = loose_ids(repo)?;
    ids.extend(packed_ids(repo)?);
    let id = repack(repo, &ids)?;
    Ok(format!("Packed {} objects into pack-{id}.pack\n", ids.len()).into_bytes())
}
