//! A chain is one small mutable manifest and immutable, content-addressed
//! layers. Never rewrite or expire a layer a concurrent reader might be using.
mod rebuild;
use super::{format, invalid, CommitGraph, Repository};
use crate::object::{HashKind, ObjectId};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;

const SINGLE: &str = "commit-graph";
const DIRECTORY: &str = "commit-graphs";
const CHAIN: &str = "commit-graph-chain";
const RECEIPT: &str = "commit-graph.checksum";
const MAX_LAYERS: usize = 256; // A one-byte count of *preceding* layers.

fn layer(id: ObjectId) -> String {
    format!("graph-{id}.graph")
}

fn directory(parent: &File, name: &str) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(fs::openat(parent, name, flags, Mode::empty())?.into())
}

fn info(repo: &Repository) -> io::Result<File> {
    let objects = directory(&File::open(repo.git_dir())?, "objects")?;
    directory(&objects, "info")
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn read(dir: &File, name: &str, limit: usize) -> io::Result<Vec<u8>> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(fs::openat(dir, name, flags, Mode::empty())?);
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > limit as u64 {
        return Err(invalid("invalid or oversized commit-graph file"));
    }
    let mut bytes = Vec::new();
    file.take(meta.len() + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(changed());
    }
    Ok(bytes)
}

fn manifest(hash: HashKind, bytes: &[u8]) -> io::Result<Vec<ObjectId>> {
    let width = hash.hex_len();
    let lines = bytes.chunks_exact(width + 1);
    let bad = || invalid("invalid commit-graph chain");
    if bytes.is_empty() || !lines.remainder().is_empty() || lines.len() > MAX_LAYERS {
        return Err(bad());
    }
    let mut ids = Vec::new();
    for line in lines {
        let text = std::str::from_utf8(&line[..width]).map_err(|_| bad())?;
        let id = hash.parse(text).map_err(|_| bad())?;
        if line[width] != b'\n' || text != id.to_string() || ids.contains(&id) {
            return Err(bad());
        }
        ids.push(id);
    }
    Ok(ids)
}

#[derive(PartialEq)]
struct Snapshot {
    hash: HashKind,
    single: Option<Vec<u8>>,
    chain: Vec<ObjectId>,
}

impl Snapshot {
    fn read(hash: HashKind, info: &File, dir: Option<&File>) -> io::Result<Self> {
        let single = optional(read(info, SINGLE, format::LIMIT))?;
        if let Some(bytes) = &single {
            format::check_version(hash, bytes)?;
        }
        let mut chain = Vec::new();
        if let Some(dir) = dir {
            if let Some(bytes) = optional(read(dir, CHAIN, MAX_LAYERS * (hash.hex_len() + 1)))? {
                chain = manifest(hash, &bytes)?;
            }
        }
        Ok(Self {
            hash,
            single,
            chain,
        })
    }

    fn load(&self, dir: Option<&File>) -> io::Result<Loaded> {
        let mut data = Loaded::default();
        if let Some(bytes) = &self.single {
            if !self.chain.is_empty() {
                return Err(invalid("both single and split commit-graphs present"));
            }
            data.add(self.hash, bytes)?;
        } else if let Some(dir) = dir {
            for &id in &self.chain {
                let bytes = read(dir, &layer(id), format::LIMIT - data.size)?;
                if !bytes.ends_with(id.as_bytes()) {
                    return Err(invalid("misnamed commit-graph layer"));
                }
                data.add(self.hash, &bytes)?;
            }
        }
        Ok(data)
    }
}

#[derive(Default)]
struct Loaded {
    graph: CommitGraph,
    positions: Vec<ObjectId>,
    hashes: Vec<ObjectId>,
    size: usize,
}

impl Loaded {
    fn check_capacity(&self, next: usize) -> io::Result<()> {
        if self.hashes.len() >= MAX_LAYERS || next > format::LIMIT - self.size {
            return Err(invalid("commit-graph chain too large; use --split=replace"));
        }
        Ok(())
    }

    fn add(&mut self, hash: HashKind, bytes: &[u8]) -> io::Result<()> {
        self.check_capacity(bytes.len())?;
        let id = format::decode(
            hash,
            bytes,
            &self.hashes,
            &mut self.positions,
            &mut self.graph,
        )?;
        self.hashes.push(id);
        self.size += bytes.len();
        Ok(())
    }
}

// The tip digest also commits to the entire ordered BASE list. We check every
// layer's name and checksum even on receipt hits; foreign graphs must first
// prove coverage against objects.
fn receipt(repo: &Repository) -> io::Result<Option<ObjectId>> {
    let hash = repo.hash_kind();
    optional(read(&File::open(repo.git_dir())?, RECEIPT, hash.len()))?
        .map(|bytes| hash.from_slice(&bytes))
        .transpose()
}

fn remember(repo: &Repository, id: ObjectId) {
    // This is only an optimization. Never replace an unreadable file or
    // silently overwrite unexpected bytes while repairing a broken receipt.
    let update = || -> io::Result<()> {
        let dir = File::open(repo.git_dir())?;
        let before = optional(read(&dir, RECEIPT, format::LIMIT))?;
        if let Some(bytes) = &before {
            if bytes.len() != repo.hash_kind().len() {
                rebuild::preserve(repo, bytes)?;
            }
        }
        let mut temp = tempfile::NamedTempFile::new_in(repo.git_dir())?;
        temp.write_all(id.as_bytes())?;
        if optional(read(&dir, RECEIPT, format::LIMIT))? != before {
            return Err(changed());
        }
        temp.persist(repo.git_dir().join(RECEIPT))?;
        Ok(())
    };
    if let Err(error) = update() {
        eprintln!("Commit-graph written but receipt not updated: {error}");
    }
}

impl CommitGraph {
    fn load(repo: &Repository, split: bool, verify: bool) -> io::Result<Self> {
        let info = info(repo)?;
        let dir = optional(directory(&info, DIRECTORY))?;
        let state = Snapshot::read(repo.hash_kind(), &info, dir.as_ref())?;
        if split && state.chain.is_empty() {
            return Err(invalid("no split commit-graph"));
        }
        let data = state.load(dir.as_ref())?;
        let id = data
            .hashes
            .last()
            .ok_or_else(|| invalid("no commit-graph"))?;
        if verify || receipt(repo).ok().flatten() != Some(*id) {
            data.graph.check_objects(repo)?;
        }
        Ok(data.graph)
    }

    pub fn read(repo: &Repository) -> io::Result<Self> {
        Self::load(repo, false, false)
    }

    pub fn verify(repo: &Repository) -> io::Result<usize> {
        Ok(Self::load(repo, false, true)?.rows.len())
    }

    pub fn verify_split(repo: &Repository) -> io::Result<usize> {
        Ok(Self::load(repo, true, true)?.rows.len())
    }

    // GC also copies retired layers, including those left by consolidation.
    // Verify their full dependency chains, not just their filenames. Visit
    // longest chains first so a linear history needs only one further pass.
    pub(crate) fn verify_gc(repo: &Repository, layers: Vec<ObjectId>) -> io::Result<()> {
        let info = info(repo)?;
        let dir = optional(directory(&info, DIRECTORY))?;
        // A native rewrite or crash can leave a stale receipt, both complete
        // layouts, or only unpublished layers. No hint authorizes GC: validate
        // its shape and check each graph independently against the objects.
        receipt(repo)?;
        let mut state = Snapshot::read(repo.hash_kind(), &info, dir.as_ref())?;
        if let Some(bytes) = state.single.take() {
            let mut single = Loaded::default();
            single.add(state.hash, &bytes)?;
            single.graph.check_objects(repo)?;
        }
        state.load(dir.as_ref())?.graph.check_objects(repo)?;
        if layers.is_empty() {
            return Ok(());
        }
        let dir = dir.ok_or_else(changed)?;
        let mut seen: std::collections::HashSet<_> = state.chain.into_iter().collect();
        let mut retired = Vec::new();
        let mut remaining = format::LIMIT;
        for id in layers {
            state.hash.check(id)?;
            if !seen.contains(&id) {
                let bytes = read(&dir, &layer(id), remaining)?;
                remaining -= bytes.len();
                let mut chain = format::bases(state.hash, &bytes)?;
                chain.push(id);
                retired.push(chain);
            }
        }
        retired.sort_unstable_by_key(|chain| std::cmp::Reverse(chain.len()));
        let mut budget = format::LIMIT;
        for chain in retired {
            if !seen.contains(chain.last().unwrap()) {
                let copy = Snapshot {
                    hash: state.hash,
                    single: None,
                    chain,
                }
                .load(Some(&dir))?;
                budget = budget
                    .checked_sub(copy.size)
                    .ok_or_else(|| invalid("too many retired commit-graphs"))?;
                copy.graph.check_objects(repo)?;
                seen.extend(copy.hashes);
            }
        }
        Ok(())
    }

    /// Rebuild from HEAD and all refs, not from the previous graph.
    pub fn write(repo: &Repository, changed_paths: bool) -> io::Result<usize> {
        let info = info(repo)?;
        let mut lock = Lock::new(&info, SINGLE)?;
        let hash = repo.hash_kind();
        let before = optional(read(&info, SINGLE, format::LIMIT))?;
        if let Some(bytes) = &before {
            rebuild::check_hash(hash, bytes)?;
        }
        if optional(directory(&info, DIRECTORY))?.is_some() {
            return Err(invalid(
                "use --split=replace to rebuild a split commit-graph",
            ));
        }
        let graph = Self::default().build_layer(repo, changed_paths, false)?;
        let (id, bytes) = format::encode(hash, &graph, changed_paths, &[], &[])?;
        lock.stage(&bytes)?;
        if let Some(bytes) = &before {
            if format::digest(hash, bytes).is_err() {
                rebuild::preserve(repo, bytes)?;
            }
        }
        if optional(directory(&info, DIRECTORY))?.is_some()
            || optional(read(&info, SINGLE, format::LIMIT))? != before
        {
            return Err(changed());
        }
        lock.commit(SINGLE, &bytes)?;
        remember(repo, id);
        Ok(graph.rows.len())
    }

    /// Append only new commits, or replace the chain with one reachable layer.
    pub fn write_split(repo: &Repository, changed_paths: bool, replace: bool) -> io::Result<usize> {
        let info = info(repo)?;
        // Exclude both forms of Git writer, including during conversion.
        let single_lock = Lock::new(&info, SINGLE)?;
        let existing = optional(directory(&info, DIRECTORY))?;
        if replace {
            if let Some(dir) = &existing {
                if optional(read(&info, SINGLE, format::LIMIT))?.is_none() {
                    return rebuild::split(repo, changed_paths, &info, &single_lock, dir);
                }
            }
        }
        let before = Snapshot::read(repo.hash_kind(), &info, existing.as_ref())?;
        let mut base = before.load(existing.as_ref())?;
        base.graph.check_objects(repo)?;
        let single = before.single.as_ref().map(|bytes| (base.hashes[0], bytes));
        if replace {
            base = Loaded::default();
        }
        let dates = base.graph.rows.values().all(|r| r.corrected.is_some());
        let new = base.graph.build_layer(repo, changed_paths, dates)?;
        let count = base.positions.len() + new.rows.len();
        let addition = if new.rows.is_empty() {
            None
        } else {
            let (id, bytes) = format::encode(
                before.hash,
                &new,
                changed_paths,
                &base.hashes,
                &base.positions,
            )?;
            base.check_capacity(bytes.len())?;
            Some((id, bytes))
        };
        // No directory or layer is created on a build failure. A native Git
        // writer may have finished since the snapshot; check under its lock.
        let dir = match existing {
            Some(dir) => dir,
            None => {
                fs::mkdirat(&info, DIRECTORY, Mode::from_raw_mode(0o777))?;
                info.sync_all()?;
                directory(&info, DIRECTORY)?
            }
        };
        let mut lock = Lock::new(&dir, CHAIN)?;
        if Snapshot::read(repo.hash_kind(), &info, Some(&dir))? != before {
            return Err(changed());
        }
        if let Some((id, bytes)) = single {
            // Keep a content-addressed copy even on consolidation. Only retire
            // Git's higher-priority single name once the chain is durable.
            store(&dir, id, bytes)?;
        }
        let mut hashes = base.hashes;
        if let Some((id, bytes)) = addition {
            store(&dir, id, &bytes)?;
            hashes.push(id);
        }
        let text: String = hashes.iter().map(|id| format!("{id}\n")).collect();
        lock.stage(text.as_bytes())?;
        dir.sync_all()?;
        single_lock.check()?;
        before.recheck(&info, &dir, &hashes)?;
        if hashes != before.chain {
            lock.commit(CHAIN, text.as_bytes())?;
        }
        if let Some((id, bytes)) = single {
            if read(&info, SINGLE, bytes.len())? != *bytes
                || read(&dir, &layer(id), bytes.len())? != *bytes
                || read(&dir, CHAIN, text.len())? != text.as_bytes()
                || !same_file(&info, DIRECTORY, &dir)?
            {
                return Err(changed());
            }
            fs::unlinkat(&info, SINGLE, AtFlags::empty())?;
            info.sync_all()?;
        }
        remember(repo, *hashes.last().unwrap());
        Ok(count)
    }
}

fn changed() -> io::Error {
    invalid("commit-graph changed during publication")
}

impl Snapshot {
    fn recheck(&self, info: &File, dir: &File, hashes: &[ObjectId]) -> io::Result<()> {
        // Do not validate only the manifest: a layer can disappear or be
        // replaced while we calculate the new frontier.
        let mut remaining = format::LIMIT;
        for &id in hashes {
            let bytes = read(dir, &layer(id), remaining)?;
            if format::digest(self.hash, &bytes)? != id {
                return Err(changed());
            }
            remaining -= bytes.len();
        }
        if !hashes.starts_with(&self.chain) {
            // Consolidation must not conceal a concurrent edit to an old layer.
            for &id in &self.chain {
                if format::digest(self.hash, &read(dir, &layer(id), format::LIMIT)?)? != id {
                    return Err(changed());
                }
            }
        }
        if !same_file(info, DIRECTORY, dir)? || Self::read(self.hash, info, Some(dir))? != *self {
            return Err(changed());
        }
        Ok(())
    }
}

fn same_file(dir: &File, name: &str, file: &File) -> io::Result<bool> {
    let current = fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let expected = fs::fstat(file)?;
    Ok(current.st_dev == expected.st_dev && current.st_ino == expected.st_ino)
}

struct Lock<'a> {
    dir: &'a File,
    name: String,
    file: File,
}

impl<'a> Lock<'a> {
    fn new(dir: &'a File, target: &str) -> io::Result<Self> {
        let name = format!("{target}.lock");
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = fs::openat(dir, name.as_str(), flags, Mode::from_raw_mode(0o666))?.into();
        Ok(Self { dir, name, file })
    }

    fn stage(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)?;
        self.file.sync_all()
    }

    fn check(&self) -> io::Result<()> {
        if !same_file(self.dir, &self.name, &self.file)? {
            return Err(changed());
        }
        Ok(())
    }

    fn commit(self, name: &str, expected: &[u8]) -> io::Result<()> {
        if read(self.dir, &self.name, expected.len())? != expected {
            return Err(changed());
        }
        self.check()?;
        fs::renameat(self.dir, self.name.as_str(), self.dir, name)?;
        self.dir.sync_all()
    }
}

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        if self.check().is_ok() {
            let _ = fs::unlinkat(self.dir, self.name.as_str(), AtFlags::empty());
        }
    }
}

fn store(dir: &File, id: ObjectId, bytes: &[u8]) -> io::Result<()> {
    let name = layer(id);
    let mut lock = Lock::new(dir, &name)?;
    lock.stage(bytes)?;
    lock.check()?;
    match fs::linkat(
        dir,
        lock.name.as_str(),
        dir,
        name.as_str(),
        AtFlags::empty(),
    ) {
        Ok(()) => Ok(()),
        Err(Errno::EXIST) if read(dir, &name, bytes.len())? == bytes => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn publication_rechecks_manifest_base_and_lock_ownership() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(DIRECTORY);
        fs::create_dir(&dir).unwrap();
        let info = File::open(root.path()).unwrap();
        let graphs = File::open(&dir).unwrap();
        let (id, bytes) =
            format::encode(HashKind::Sha1, &CommitGraph::default(), false, &[], &[]).unwrap();
        let manifest = dir.join(CHAIN);
        let path = dir.join(layer(id));
        let text = format!("{id}\n");
        fs::write(&manifest, &text).unwrap();
        store(&graphs, id, &bytes).unwrap();
        let before = Snapshot::read(HashKind::Sha1, &info, Some(&graphs)).unwrap();
        let check = || before.recheck(&info, &graphs, &[id]);
        check().unwrap();
        let mut lock = Lock::new(&graphs, CHAIN).unwrap();
        lock.stage(text.as_bytes()).unwrap();
        // Noncooperating writers may change any of these after staging.
        fs::write(&manifest, format!("{}\n", ObjectId::from_bytes([1; 20]))).unwrap();
        assert!(check().is_err());
        fs::write(&manifest, &text).unwrap();
        fs::write(&path, id.as_bytes()).unwrap(); // intact trailer, different body
        assert!(check().is_err());
        fs::write(&path, bytes).unwrap();
        let replacement = dir.join(&lock.name);
        fs::remove_file(&replacement).unwrap();
        fs::write(&replacement, &text).unwrap();
        assert!(lock.commit(CHAIN, text.as_bytes()).is_err());
        assert_eq!(fs::read_to_string(replacement).unwrap(), text);
        assert_eq!(fs::read_to_string(manifest).unwrap(), text);
    }

    #[test]
    fn layer_count_and_combined_size_are_bounded_before_append() {
        let mut loaded = Loaded {
            size: format::LIMIT - 1,
            ..Loaded::default()
        };
        loaded.check_capacity(1).unwrap();
        assert!(loaded.check_capacity(2).is_err());
        let mut text = String::new();
        for byte in 0..=u8::MAX {
            text.push_str(&format!("{}\n", ObjectId::from_bytes([byte; 20])));
        }
        loaded.hashes = manifest(HashKind::Sha1, text.as_bytes()).unwrap();
        assert!(loaded.check_capacity(1).is_err());
        text.push_str(&format!("{}\n", ObjectId::from_bytes([1; 20])));
        assert!(manifest(HashKind::Sha1, text.as_bytes()).is_err());
    }
}
