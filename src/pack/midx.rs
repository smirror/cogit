//! A multi-pack-index is a hint, never a source of objects. Point lookups
//! validate one pair. Maintenance independently verifies every physical copy.
mod format;
mod lock;

use super::{
    indexes, invalid, load, read_file, require_directory, HashKind, ObjectId, Repository,
    MAX_COUNT, MAX_WORK,
};
use crate::object::store::Stamp;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub(super) const NAME: &str = "multi-pack-index";
pub(super) use lock::Lock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Location {
    pack: usize,
    offset: usize,
}

#[derive(Debug)]
struct Index {
    names: Vec<String>,
    rows: Vec<(ObjectId, Location)>,
    fanout: [u32; 256],
}

impl Index {
    fn lookup(&self, id: &ObjectId) -> Option<Location> {
        let bucket = usize::from(id.as_bytes()[0]);
        let start = if bucket == 0 {
            0
        } else {
            self.fanout[bucket - 1] as usize
        };
        let slice = &self.rows[start..self.fanout[bucket] as usize];
        let i = slice.binary_search_by_key(id, |row| row.0).ok()?;
        Some(slice[i].1)
    }
}

pub(super) fn stamp(path: &Path) -> io::Result<Stamp> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(invalid("expected a regular pack or index file"));
    }
    Ok(Stamp::of(&meta))
}

// Cache only decoded hints here, never missing IDs. `pack::Cache` owns the packs.
// A store can outlive repack, an index replacement or GC directory exchange.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cache(Arc<Mutex<Option<Cached>>>);

#[derive(Debug)]
struct Cached {
    kind: HashKind,
    stamp: Stamp,
    index: Option<Box<Index>>,
}

impl Cache {
    fn candidate(&self, dir: &Path, id: &ObjectId) -> Option<(PathBuf, usize)> {
        let path = dir.join(NAME);
        let stamp = stamp(&path).ok()?;
        let mut cached = self.0.lock().ok()?;
        let kind = id.kind();
        if cached
            .as_ref()
            .is_none_or(|old| old.kind != kind || old.stamp != stamp)
        {
            let bytes = read_file(&path, format::limit(kind)).ok()?;
            let index = format::decode(&bytes, kind).ok().map(Box::new);
            *cached = Some(Cached { kind, stamp, index });
        }
        let index = cached.as_ref()?.index.as_ref()?;
        let location = index.lookup(id)?;
        Some((dir.join(&index.names[location.pack]), location.offset))
    }

    /// A pair that should hold `id`, and where. The caller must verify both.
    pub(super) fn locate(&self, root: &Path, id: &ObjectId) -> Option<(PathBuf, usize)> {
        let dir = root.join("pack");
        require_directory(root)
            .and_then(|_| require_directory(&dir))
            .ok()?;
        self.candidate(&dir, id)
    }
}

// Compare the complete inventory again after verification, including same-name
// replacements. Native Git does not participate in the workspace guard.
#[derive(PartialEq, Eq)]
struct Sources(BTreeMap<PathBuf, [Stamp; 2]>);

impl Sources {
    fn capture(root: &Path) -> io::Result<Self> {
        let mut pairs = BTreeMap::new();
        for path in indexes(root)? {
            let stamps = [stamp(&path)?, stamp(&path.with_extension("pack"))?];
            pairs.insert(path, stamps);
        }
        Ok(Self(pairs))
    }

    fn names(&self) -> io::Result<Vec<String>> {
        self.0
            .keys()
            .map(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| format::valid_name(s))
                    .map(str::to_owned)
                    .ok_or_else(|| invalid("unsafe multi-pack-index pack name"))
            })
            .collect()
    }

    fn scan(
        &self,
        kind: HashKind,
        mut visit: impl FnMut(ObjectId, Location) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut budget = MAX_WORK;
        let mut remaining = MAX_COUNT;
        for (number, path) in self.0.keys().enumerate() {
            let pack = load(path, kind)?;
            remaining = remaining
                .checked_sub(pack.ids().count())
                .ok_or_else(|| invalid("too many multi-pack-index entries"))?;
            pack.verify(&mut budget)?;
            for row in pack.rows() {
                visit(
                    row.id,
                    Location {
                        pack: number,
                        offset: row.offset,
                    },
                )?;
            }
        }
        Ok(())
    }
}

fn changed() -> io::Error {
    invalid("packs or multi-pack-index changed during maintenance; retry")
}

/// Compare all IDs and selected locations with actual packs. A Git writer may
/// prefer a different copy of a duplicate ID; any verified copy is correct.
pub fn verify(repo: &Repository) -> io::Result<usize> {
    let root = repo.git_dir().join("objects");
    let dir = root.join("pack");
    require_directory(&root)?;
    require_directory(&dir)?;
    let path = dir.join(NAME);
    let before = stamp(&path)?;
    let kind = repo.hash_kind();
    let index = format::decode(&read_file(&path, format::limit(kind))?, kind)?;
    let sources = Sources::capture(&root)?;
    if index.names != sources.names()? {
        return Err(invalid("stale multi-pack-index pack list"));
    }
    let mut matched = 0;
    sources.scan(kind, |id, location| {
        let expected = index
            .lookup(&id)
            .ok_or_else(|| invalid("missing multi-pack-index object"))?;
        if expected == location {
            matched += 1;
        }
        Ok(())
    })?;
    if matched != index.rows.len() {
        return Err(invalid("incorrect multi-pack-index location"));
    }
    if before != stamp(&path)? || sources != Sources::capture(&root)? {
        return Err(changed());
    }
    Ok(matched)
}

/// Rebuild from pack pairs, never from an earlier index. The CLI also holds
/// the shared object-directory guard (GC uses this on a private store).
pub fn write(repo: &Repository) -> io::Result<usize> {
    let _workspace = crate::workspace::guard(repo, false)?;
    let root = repo.git_dir().join("objects");
    Lock::acquire(&root, repo.hash_kind())?.rebuild(&root)
}
