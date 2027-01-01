//! Verified pairs shared by every store of one `Repository`. Nothing outlives
//! the command. Each lookup lists the pairs and compares their stamps again.
use super::index::Row;
use super::{midx, read_file, read_index, Pack, MAX_PACK};
use crate::object::store::Stamp;
use crate::object::ObjectId;
use std::collections::BTreeMap;
use std::io;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Shared by all pairs. A larger working set falls back to loading per lookup.
const LIMIT: usize = MAX_PACK;

#[derive(Clone, Debug, Default)]
pub(crate) struct Cache {
    pub(super) midx: midx::Cache,
    pairs: Arc<Mutex<Pairs>>,
}

#[derive(Default)]
struct Pairs(BTreeMap<PathBuf, Pair>);

struct Pair {
    stamps: [Stamp; 2],
    loaded: Loaded,
}

enum Loaded {
    /// No requested ID was in this index yet, so its pack was never opened.
    Index(Arc<(Vec<Row>, ObjectId)>),
    Pack(Arc<Pack>),
}

impl Loaded {
    fn size(&self) -> usize {
        match self {
            Self::Index(index) => index.0.len() * size_of::<Row>(),
            Self::Pack(pack) => pack.size(),
        }
    }
}

// Omit object bytes from the derived output of Repository and ObjectStore.
impl std::fmt::Debug for Pairs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Pairs {
    fn insert(&mut self, path: &Path, pair: Pair, limit: usize) {
        self.0.remove(path);
        let used: usize = self.0.values().map(|p| p.loaded.size()).sum();
        if used + pair.loaded.size() > limit {
            self.0.clear();
        }
        if pair.loaded.size() <= limit {
            self.0.insert(path.to_owned(), pair);
        }
    }
}

fn stamps(path: &Path) -> io::Result<[Stamp; 2]> {
    Ok([
        midx::stamp(path)?,
        midx::stamp(&path.with_extension("pack"))?,
    ])
}

impl Cache {
    /// The pack containing `id`, or None without opening a pack that lacks it.
    pub(super) fn find(&self, path: &Path, id: &ObjectId) -> io::Result<Option<Arc<Pack>>> {
        // Hold the lock while loading: a second reader needs the same pack.
        let mut pairs = self.pairs.lock().unwrap_or_else(PoisonError::into_inner);
        // Leave a missing or unsafe file to the loader and its diagnostics.
        let before = stamps(path).ok();
        // Only an old enough change time proves that a later write changes it.
        let settled = before.iter().flatten().all(Stamp::settled);
        let known = pairs
            .0
            .get(path)
            .filter(|pair| Some(&pair.stamps) == before.as_ref())
            .map(|pair| &pair.loaded);
        let index = match known {
            Some(Loaded::Pack(pack)) => return Ok(pack.contains(id).then(|| Arc::clone(pack))),
            Some(Loaded::Index(index)) => Arc::clone(index),
            None => Arc::new(read_index(path, id.kind())?),
        };
        let (rows, hash) = &*index;
        let pack = if rows.binary_search_by_key(id, |row| row.id).is_ok() {
            let data = read_file(&path.with_extension("pack"), MAX_PACK)?;
            Some(Arc::new(Pack::parse(data, rows, *hash)?))
        } else {
            None
        };
        if let Some(stamps) =
            before.filter(|old| settled && stamps(path).is_ok_and(|now| now == *old))
        {
            let loaded = match &pack {
                Some(pack) => Loaded::Pack(Arc::clone(pack)),
                None => Loaded::Index(index),
            };
            pairs.insert(path, Pair { stamps, loaded }, LIMIT);
        }
        Ok(pack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::blob::Blob;
    use crate::repository::Repository;
    use std::collections::BTreeSet;
    use std::fs;
    use std::time::Duration;

    fn fixture() -> (tempfile::TempDir, Repository, ObjectId, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(dir.path()).unwrap();
        let blob = Blob::new(b"only in a pack".to_vec());
        let id = repo.objects().write_blob(&blob).unwrap();
        let name = super::super::repack(&repo, &BTreeSet::from([id])).unwrap();
        let hex = id.to_string();
        let objects = repo.git_dir().join("objects");
        fs::remove_file(objects.join(&hex[..2]).join(&hex[2..])).unwrap();
        let path = objects.join(format!("pack/pack-{name}.idx"));
        (dir, repo, id, path)
    }

    fn settle() {
        std::thread::sleep(Duration::from_millis(150));
    }

    #[test]
    fn stores_share_one_verified_pack_until_either_file_changes() {
        let (_dir, repo, id, path) = fixture();
        settle();
        let find = || repo.packs.find(&path, &id).unwrap().unwrap();
        let first = find();
        repo.objects().read_blob(&id).unwrap();
        assert!(Arc::ptr_eq(&first, &find()));
        let absent = repo.hash_kind().digest(b"absent");
        assert!(repo.packs.find(&path, &absent).unwrap().is_none());

        // The same bytes in another file are another version, for both members.
        for file in [path.clone(), path.with_extension("pack")] {
            let old = find();
            let copy = file.with_extension("tmp");
            fs::copy(&file, &copy).unwrap();
            fs::rename(&copy, &file).unwrap();
            settle();
            assert!(!Arc::ptr_eq(&old, &find()));
            repo.objects().read_blob(&id).unwrap();
        }

        // Same-size damage in place, then a missing member, after a cache hit.
        let pack = path.with_extension("pack");
        let good = fs::read(&pack).unwrap();
        let mut bad = good.clone();
        bad[20] ^= 1;
        fs::remove_file(&pack).unwrap();
        fs::write(&pack, &good).unwrap();
        settle();
        assert!(Arc::ptr_eq(&find(), &find()));
        fs::write(&pack, bad).unwrap();
        assert!(repo.objects().read_blob(&id).is_err());
        fs::write(&pack, good).unwrap();
        repo.objects().read_blob(&id).unwrap();
        fs::remove_file(pack).unwrap();
        assert!(repo.objects().read_blob(&id).is_err());
    }

    #[test]
    fn a_version_changed_just_now_is_not_reused() {
        let (_dir, repo, id, path) = fixture();
        let link = path.with_extension("link");
        loop {
            // Adding and removing a link only updates the change time.
            fs::hard_link(path.with_extension("pack"), &link).unwrap();
            fs::remove_file(&link).unwrap();
            repo.packs.find(&path, &id).unwrap().unwrap();
            // A stalled test machine may have let the file settle meanwhile.
            if !stamps(&path).unwrap()[1].settled() {
                break;
            }
        }
        assert!(repo.packs.pairs.lock().unwrap().0.is_empty());
    }

    #[test]
    fn a_miss_keeps_the_index_but_never_opens_the_pack() {
        let (_dir, repo, id, path) = fixture();
        let pack = path.with_extension("pack");
        let good = fs::read(&pack).unwrap();
        fs::write(&pack, b"damaged").unwrap();
        settle();
        let absent = repo.hash_kind().digest(b"absent");
        for _ in 0..2 {
            assert!(repo.packs.find(&path, &absent).unwrap().is_none());
        }
        assert!(repo.packs.find(&path, &id).is_err());
        fs::write(&pack, good).unwrap();
        repo.packs.find(&path, &id).unwrap().unwrap();
    }

    #[test]
    fn total_size_is_bounded_and_an_oversized_pair_is_not_kept() {
        let (_dir, repo, id, path) = fixture();
        let pack = repo.packs.find(&path, &id).unwrap().unwrap();
        let size = pack.size();
        let pair = || Pair {
            stamps: stamps(&path).unwrap(),
            loaded: Loaded::Pack(Arc::clone(&pack)),
        };
        let mut pairs = Pairs::default();
        let limit = 2 * size;
        for (name, count) in [("a", 1), ("b", 2), ("b", 2), ("c", 1), ("d", 2)] {
            pairs.insert(Path::new(name), pair(), limit);
            assert_eq!(pairs.0.len(), count);
            assert!(pairs.0.contains_key(Path::new(name)));
        }
        pairs.insert(Path::new("e"), pair(), size - 1);
        assert!(pairs.0.is_empty());
    }
}
