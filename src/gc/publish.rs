//! Never unlink members of a live pair. Prepare a complete second object
//! directory, verify it in isolation, and make it visible in one exchange.
use super::inventory::{bytes, changed, inventory};
use super::{
    guard, invalid, pack, BTreeSet, File, FlockOperation, Inventory, ObjectId, Repository,
};
use crate::staging_dir::Staging;
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn exchange(live: &File, private: &File) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags};
    renameat_with(live, "objects", private, "objects", RenameFlags::EXCHANGE)?;
    Ok(())
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
fn exchange(_: &File, _: &File) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic directory exchange required",
    ))
}

pub(super) struct Staged {
    temp: Staging,
    repo: Repository,
    sealed: Inventory,
    _objects: File,
}

impl Staged {
    pub fn prepare(
        live: &Repository,
        before: &Inventory,
        keep: &BTreeSet<ObjectId>,
    ) -> io::Result<Self> {
        let temp = Staging::new(live.git_dir(), "gc-")?;
        // An isolated view lets the normal pack reader verify the new pair
        // without fallback to any old copy. No source files are hard-linked.
        let dir = temp.path().join(".cogit");
        // The isolated reader needs the object format, never live refs or
        // their backend declaration. No reftable files enter the exchange.
        fs::create_dir_all(dir.join("refs"))?;
        fs::write(dir.join("HEAD"), b"ref: refs/heads/main\n")?;
        fs::write(dir.join("config"), live.isolated_object_config())?;
        for (name, stamp) in before {
            if !objects(name) {
                continue;
            }
            let source = live.git_dir().join(name);
            let target = dir.join(name);
            if stamp.directory {
                fs::create_dir(&target)?;
                fs::set_permissions(target, fs::symlink_metadata(source)?.permissions())?;
            } else {
                let source = stamp.open(&source)?;
                let mut dest = File::create_new(target)?;
                dest.set_permissions(source.metadata()?.permissions())?;
                if io::copy(&mut source.take(stamp.size + 1), &mut dest)? != stamp.size {
                    return Err(changed());
                }
            }
        }
        let repo = Repository::discover(temp.path())?;
        if repo.hash_kind() != live.hash_kind() {
            return Err(changed());
        }
        if repo.git_dir() != dir {
            return Err(changed());
        }
        let objects = guard(&repo, FlockOperation::NonBlockingLockExclusive)?;
        let pair = if keep.is_empty() {
            None
        } else {
            Some(format!(
                "objects/pack/pack-{}.",
                pack::write_pair(&repo, keep, false)?
            ))
        };
        for (name, stamp) in before.iter().rev() {
            if !name.starts_with("objects/")
                || name.starts_with("objects/info")
                || name == "objects/pack"
                || name == "objects/pack/multi-pack-index"
                || pair.as_ref().is_some_and(|p| name.starts_with(p))
            {
                continue;
            }
            if stamp.directory {
                fs::remove_dir(dir.join(name))?;
            } else {
                fs::remove_file(dir.join(name))?;
            }
        }
        if before.contains_key("objects/pack/multi-pack-index") {
            pack::midx::write(&repo)?;
            pack::midx::verify(&repo)?;
        }
        let sealed = inventory(&repo, None)?;
        if !pack::loose_ids(&repo)?.is_empty() || pack::packed_ids(&repo)? != *keep {
            return Err(invalid("replacement pack did not verify in isolation"));
        }
        for name in sealed
            .keys()
            .rev()
            .filter(|name| name.starts_with("objects"))
        {
            File::open(dir.join(name))?.sync_all()?;
        }
        Ok(Self {
            temp,
            repo,
            sealed,
            _objects: objects,
        })
    }

    pub fn publish(
        self,
        live: &Repository,
        workspace: &File,
        before: &Inventory,
    ) -> io::Result<Retired> {
        self.temp.check()?;
        let private = File::open(self.repo.git_dir())?;
        if inventory(&self.repo, None)? != self.sealed {
            return Err(changed());
        }
        let verify = |owned: Option<&std::path::Path>| {
            let now = super::inventory::inventory_except(live, |p| {
                p == self.temp.path() || Some(p) == owned
            })?;
            if now != *before {
                return Err(changed());
            }
            self.temp.check()
        };
        if live.reftable()? {
            crate::refs::reftable::with_manifest_lock(
                live,
                |lock| verify(Some(lock)),
                || exchange(workspace, &private),
            )?;
        } else {
            verify(None)?;
            exchange(workspace, &private)?;
        }
        // No recursive TempDir cleanup beyond this point. On *any* error
        // preserve the detached original; an unknown gc-* blocks the next GC.
        let path = self.temp.keep();
        workspace.sync_all()?;
        private.sync_all()?;
        Ok(Retired {
            path,
            repo: self.repo,
            sealed: self.sealed,
            _objects: self._objects,
        })
    }
}

pub(super) struct Retired {
    path: PathBuf,
    repo: Repository,
    sealed: Inventory,
    _objects: File,
}

fn objects(name: &str) -> bool {
    name == "objects" || name.starts_with("objects/")
}

impl Retired {
    pub fn finish(self, live: &Repository, before: &Inventory) -> io::Result<u64> {
        let old = inventory(&self.repo, None)?;
        let now = inventory(live, Some(&self.path))?;
        // The only allowed difference in either manifest is the exchange.
        for (current, metadata, store) in
            [(&now, before, &self.sealed), (&old, &self.sealed, before)]
        {
            let mut expected = metadata
                .iter()
                .filter(|(n, _)| !objects(n))
                .chain(store.iter().filter(|(n, _)| objects(n)));
            if current.len() != expected.clone().count()
                || expected.any(|(n, s)| current.get(n) != Some(s))
            {
                return Err(changed());
            }
        }
        // Delete only the listed files, never an unexpected late arrival.
        for (name, stamp) in old.iter().rev() {
            let path = self.repo.git_dir().join(name);
            if !stamp.matches(&fs::symlink_metadata(&path)?) {
                return Err(changed());
            }
            if stamp.directory {
                fs::remove_dir(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        fs::remove_dir(self.repo.git_dir())?;
        fs::remove_dir(self.path)?;
        Ok(bytes(&now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::blob::Blob;

    #[test]
    fn displaced_gc_directory_does_not_remove_the_replacement() {
        let work = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(work.path()).unwrap();
        let workspace = crate::workspace::guard(&repo, false).unwrap();
        let before = inventory(&repo, None).unwrap();
        let staged = Staged::prepare(&repo, &before, &BTreeSet::new()).unwrap();
        let path = staged.temp.path().to_owned();
        fs::rename(&path, work.path().join("moved")).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("foreign"), b"keep").unwrap();
        assert!(staged.publish(&repo, &workspace, &before).is_err());
        assert_eq!(fs::read(path.join("foreign")).unwrap(), b"keep");
    }

    #[test]
    fn late_native_root_or_lock_prevents_exchange() {
        for name in ["refs/tags/late", "index.lock", "replay-state"] {
            let work = tempfile::tempdir().unwrap();
            let (repo, _) = Repository::init(work.path()).unwrap();
            let id = repo
                .objects()
                .write_blob(&Blob::new(b"late".to_vec()))
                .unwrap();
            let workspace = crate::workspace::guard(&repo, false).unwrap();
            let before = inventory(&repo, None).unwrap();
            let staged = Staged::prepare(&repo, &before, &BTreeSet::new()).unwrap();
            // The writer bypasses both advisory locks, after the pack is ready.
            let path = repo.git_dir().join(name);
            fs::write(&path, format!("{id}\n")).unwrap();
            assert!(staged.publish(&repo, &workspace, &before).is_err());
            assert_eq!(fs::read_to_string(path).unwrap(), format!("{id}\n"));
            assert_eq!(pack::loose_ids(&repo).unwrap(), BTreeSet::from([id]));
        }
    }

    #[test]
    fn interruption_at_publication_keeps_a_complete_store_on_either_side() {
        let work = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(work.path()).unwrap();
        let store = repo.objects();
        let keep = store.write_blob(&Blob::new(b"kept".to_vec())).unwrap();
        let dead = store.write_blob(&Blob::new(b"dead".to_vec())).unwrap();
        fs::write(repo.git_dir().join("refs/tags/kept"), format!("{keep}\n")).unwrap();
        let before = inventory(&repo, None).unwrap();
        let ids = BTreeSet::from([keep]);
        let workspace = crate::workspace::guard(&repo, false).unwrap();
        let staged = Staged::prepare(&repo, &before, &ids).unwrap();
        // A broken staged pair is never exposed or rescued by a loose copy.
        let pack_dir = staged.repo.git_dir().join("objects/pack");
        fs::remove_file(
            fs::read_dir(pack_dir)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path(),
        )
        .unwrap();
        assert!(staged.publish(&repo, &workspace, &before).is_err());
        assert!(inventory(&repo, None).unwrap() == before);
        let staged = Staged::prepare(&repo, &before, &ids).unwrap();
        let retired = staged.publish(&repo, &workspace, &before).unwrap();
        let backup = retired.path.clone();
        drop(retired); // process stops before retiring any original file
        drop(workspace);
        assert_eq!(pack::packed_ids(&repo).unwrap(), ids);
        assert_eq!(store.read_blob(&keep).unwrap().content(), b"kept");
        let old = Repository::discover(backup).unwrap();
        assert_eq!(pack::loose_ids(&old).unwrap(), BTreeSet::from([keep, dead]));
        assert!(crate::gc::run(&repo, true).is_err());
    }
}
