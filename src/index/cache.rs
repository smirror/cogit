//! Two unrelated shortcuts: stat compares *worktree* to index; TREE compares
//! *index* to stored directories. Neither authorizes a destructive operation.
use super::*;
use crate::object::{
    tree::{Entry, Tree},
    Object,
};
use crate::{work, workspace};
use std::os::unix::fs::MetadataExt;
use std::time::UNIX_EPOCH;

#[derive(Default, Debug)]
pub struct ScanStats {
    pub hits: usize,
    pub reads: usize,
    pub bytes: u64,
}

fn stat(meta: &fs::Metadata) -> [u8; 40] {
    let mut bytes = [0; 40];
    for (slot, n) in bytes.as_chunks_mut::<4>().0.iter_mut().zip([
        meta.ctime() as u32,
        meta.ctime_nsec() as u32,
        meta.mtime() as u32,
        meta.mtime_nsec() as u32,
        meta.dev() as u32,
        meta.ino() as u32,
        mode_bits(if meta.mode() & 0o100 != 0 {
            Mode::Executable
        } else {
            Mode::File
        }),
        meta.uid(),
        meta.gid(),
        meta.size() as u32,
    ]) {
        slot.copy_from_slice(&n.to_be_bytes());
    }
    bytes
}

// A matching mtime and size alone are not proof. Use the complete Git stat
// tuple, require high-resolution ctime, and avoid the index's entire tick.
fn reliable(meta: &fs::Metadata, state: &Loaded) -> bool {
    let Some(stamp) = state.stamp.and_then(|s| s.duration_since(UNIX_EPOCH).ok()) else {
        return false;
    };
    meta.size() <= crate::object::store::MAX_OBJECT_SIZE
        && meta.ctime_nsec() != 0
        && [meta.ctime(), meta.mtime()]
            .into_iter()
            .all(|s| s > 0 && s <= u32::MAX as i64 && (s as u64) < stamp.as_secs())
}

/// Explicit refresh: verify bytes between two metadata samples. Never turn a
/// dirty file into a clean one by recording its timestamps against an old ID.
pub fn refresh(repo: &Repository) -> io::Result<()> {
    let _guard = workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let mut state = Loaded::load(repo)?;
    check_present(repo, &state)?;
    for r in &mut state.records {
        if r.stage != 0 {
            return Err(invalid("unmerged index"));
        }
        if r.skip || r.file.intent {
            continue;
        }
        let first = work::metadata(repo, &r.path)?;
        let file = work::file(repo, &r.path)?
            .ok_or_else(|| invalid("file disappeared during refresh"))?
            .0;
        let last = work::metadata(repo, &r.path)?;
        if stat(&first) != stat(&last) || file != r.file {
            return Err(invalid(format!(
                "{:?} needs update; index not refreshed",
                String::from_utf8_lossy(&r.path)
            )));
        }
        r.stat = stat(&last);
    }
    let bytes = state.serialise(repo)?;
    // Git may record a filtered (e.g. CRLF-normalized) blob against the
    // worktree stat tuple. Only our own raw-byte refresh proves equality.
    let mut receipt = tempfile::NamedTempFile::new_in(repo.git_dir())?;
    receipt.write_all(&bytes[bytes.len() - repo.hash_kind().len()..])?;
    receipt.as_file().sync_all()?;
    receipt.persist(repo.git_dir().join(RECEIPT))?;
    lock.commit(state.checksum, &bytes)
}

const RECEIPT: &str = "index-stat.checksum";

fn refreshed(repo: &Repository, state: &Loaded) -> bool {
    let path = repo.git_dir().join(RECEIPT);
    fs::symlink_metadata(&path)
        .is_ok_and(|m| m.is_file() && m.len() == repo.hash_kind().len() as u64)
        && state
            .checksum
            .is_some_and(|id| fs::read(path).is_ok_and(|bytes| bytes == id.as_bytes()))
}

/// A missing byte spelling is not necessarily a deletion: lookup may still
/// reach the renamed file. Probe only absent names, without folding bytes or
/// conflating two directory entries (including hard links) on sensitive disks.
pub(crate) fn check_aliases(
    repo: &Repository,
    index: &Snapshot,
    paths: &BTreeSet<Vec<u8>>,
) -> io::Result<()> {
    for name in index.keys().filter(|name| !paths.contains(*name)) {
        match work::metadata(repo, name) {
            Ok(_) => return Err(work::alias(name)),
            // A directory or a replaced parent isn't a second spelling of a file.
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidData
                ) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn scan(
    repo: &Repository,
    index: &Snapshot,
    paths: &BTreeSet<Vec<u8>>,
) -> io::Result<(Snapshot, ScanStats)> {
    let state = Loaded::load(repo)?;
    if !state.matches(index) {
        return Err(invalid("index changed during scan; retry"));
    }
    check_aliases(repo, index, paths)?;
    let trusted = refreshed(repo, &state);
    let mut stats = ScanStats::default();
    let mut result = Snapshot::new();
    for r in &state.records {
        if !paths.contains(&r.path) {
            if r.skip {
                result.insert(r.path.clone(), r.file);
            }
            continue;
        }
        let hit = if trusted && !r.skip && !r.file.intent && r.stat[..8] != [0; 8] {
            let meta = work::metadata(repo, &r.path)?;
            reliable(&meta, &state) && r.stat == stat(&meta)
        } else {
            false
        };
        let entry = if hit {
            stats.hits += 1;
            r.file
        } else {
            let (file, blob) = work::file(repo, &r.path)?
                .ok_or_else(|| invalid("file disappeared during scan"))?;
            stats.reads += 1;
            stats.bytes += blob.content().len() as u64;
            file
        };
        result.insert(r.path.clone(), entry);
    }
    Ok((result, stats))
}

#[derive(Default, Debug)]
pub struct TreeStats {
    pub verified: usize,
    pub reused: usize,
    pub rebuilt: usize,
}

/// A cache-tree record names one component. Counts include descendants;
/// an invalid node has count -1, no ID, and may still have valid children.
#[derive(Default)]
struct Node {
    valid: Option<(usize, ObjectId)>,
    children: BTreeMap<Vec<u8>, Node>,
}
fn field<'a>(input: &mut &'a [u8], delimiter: u8) -> Option<&'a [u8]> {
    let at = input.iter().position(|&b| b == delimiter)?;
    let result = &input[..at];
    *input = &input[at + 1..];
    Some(result)
}
fn integer(input: &[u8]) -> Option<usize> {
    std::str::from_utf8(input).ok()?.parse().ok()
}
impl Node {
    fn decode(hash: HashKind, data: Option<&[u8]>) -> Option<Self> {
        let mut rest = data?;
        let (name, root) = Self::parse(hash, &mut rest, 0)?;
        (name.is_empty() && rest.is_empty()).then_some(root)
    }
    fn parse(hash: HashKind, input: &mut &[u8], depth: usize) -> Option<(Vec<u8>, Self)> {
        if depth >= crate::snapshot::MAX_DEPTH {
            return None;
        }
        let name = field(input, 0)?.to_vec();
        if depth > 0 && (name.contains(&b'/') || validate_path(&name).is_err()) {
            return None;
        }
        let count = field(input, b' ')?;
        let n = integer(field(input, b'\n')?)?;
        let mut node = Self::default();
        if count != b"-1" {
            let (raw, rest) = input.split_at_checked(hash.len())?;
            let id = hash.from_slice(raw).ok()?;
            *input = rest;
            node.valid = Some((integer(count)?, id));
        }
        for _ in 0..n {
            let (key, child) = Self::parse(hash, input, depth + 1)?;
            if node.children.insert(key, child).is_some() {
                return None;
            }
        }
        Some((name, node))
    }
    fn encode(&self, name: &[u8], out: &mut Vec<u8>) {
        out.extend(name);
        out.push(0);
        let count = self.valid.map_or(-1, |(n, _)| n as i64);
        writeln!(out, "{} {}", count, self.children.len()).unwrap();
        if let Some((_, id)) = self.valid {
            out.extend(id.as_bytes());
        }
        let mut children = self.children.iter().collect::<Vec<_>>();
        // Git searches cache-tree children by length first, then bytes.
        children.sort_by_key(|(key, _)| (key.len(), *key));
        for (name, node) in children {
            node.encode(name, out);
        }
    }
    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode(b"", &mut out);
        out
    }
    fn dirty(&mut self, path: &[u8]) {
        self.valid = None;
        if let Some(slash) = path.iter().position(|&c| c == b'/') {
            if let Some(child) = self.children.get_mut(&path[..slash]) {
                child.dirty(&path[slash + 1..]);
            }
        }
    }
}

pub(super) fn invalidate(
    hash: HashKind,
    data: Option<&[u8]>,
    old: &Snapshot,
    new: &Snapshot,
) -> Option<Vec<u8>> {
    let mut tree = Node::decode(hash, data)?;
    for path in old.keys().chain(new.keys()) {
        if old.get(path) != new.get(path) {
            tree.dirty(path);
        }
    }
    Some(tree.bytes())
}

// The extension is a hint, not authority. Derive expected child tuples from
// the actual sorted index, read even unselected blobs, and compare cached
// trees before skipping encoding, hashing and publication.
fn directory(
    repo: &Repository,
    records: &[Record],
    prefix: usize,
    depth: usize,
    node: &mut Node,
    stats: &mut TreeStats,
) -> io::Result<ObjectId> {
    if depth >= crate::snapshot::MAX_DEPTH {
        return Err(invalid("tree nesting limit exceeded"));
    }
    let mut entries = Vec::new();
    let mut children = BTreeMap::new();
    let mut rest = records;
    while let Some(first) = rest.first() {
        let rel = &first.path[prefix..];
        if let Some(slash) = rel.iter().position(|&b| b == b'/') {
            let name = &rel[..slash];
            let end = prefix + slash + 1;
            let n = rest.partition_point(|r| r.path.starts_with(&first.path[..end]));
            let mut child = node.children.remove(name).unwrap_or_default();
            let id = directory(repo, &rest[..n], end, depth + 1, &mut child, stats)?;
            children.insert(name.to_vec(), child);
            entries.push(Entry {
                name: name.to_vec(),
                mode: Mode::Directory,
                id,
            });
            rest = &rest[n..];
        } else {
            repo.objects().read_blob(&first.file.id)?;
            stats.verified += 1;
            entries.push(Entry {
                name: rel.to_vec(),
                mode: first.file.mode,
                id: first.file.id,
            });
            rest = &rest[1..];
        }
    }
    node.children = children;
    if let Some((count, id)) = node.valid {
        if count == records.len()
            && matches!(repo.objects().read(&id),Ok(Object::Tree(t)) if t.entries()==entries.as_slice())
        {
            stats.reused += 1;
            return Ok(id);
        }
    }
    let id = repo.objects().write(&Object::Tree(Tree::new(entries)?))?;
    node.valid = Some((records.len(), id));
    stats.rebuilt += 1;
    Ok(id)
}

pub fn write_tree(repo: &Repository) -> io::Result<(ObjectId, TreeStats)> {
    let _guard = workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let mut state = Loaded::load_for_write(repo)?;
    check_present(repo, &state)?;
    if state.records.iter().any(|r| r.stage != 0) {
        return Err(invalid("unmerged index"));
    }
    let mut tree = Node::decode(repo.hash_kind(), state.tree.as_deref()).unwrap_or_default();
    let mut stats = TreeStats::default();
    let count = state.records.len();
    state.records.retain(|r| !r.file.intent);
    let id = directory(repo, &state.records, 0, 0, &mut tree, &mut stats)?;
    // TREE counts physical entries, not expanded sparse files or split overlays.
    if count == state.records.len()
        && state.base.is_none()
        && state.directories.is_none()
        && state.checksum.is_some()
    {
        let data = tree.bytes();
        if state.tree.as_ref() != Some(&data) {
            state.tree = Some(data);
            lock.commit(state.checksum, &state.serialise(repo)?)?;
        }
    }
    Ok((id, stats))
}
