//! Git's sibling lock and atomic rename. Keep the directory pinned, and do
//! not clean up someone else's lock after a concurrent replacement.
use super::{
    changed, format, invalid, read_file, require_directory, stamp, HashKind, Sources, Stamp, NAME,
};
use rustix::fs::{open, openat, renameat, statat, unlinkat, AtFlags, Mode, OFlags};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const LOCK: &str = "multi-pack-index.lock";

fn target(dir: &Path) -> io::Result<Option<Stamp>> {
    let path = dir.join(NAME);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(meta) if meta.nlink() == 1 => stamp(&path).map(Some),
        Ok(_) => Err(invalid("unsafe multi-pack-index destination")),
    }
}

pub(in crate::pack) struct Lock {
    kind: HashKind,
    dir: File,
    file: File,
    previous: Option<Stamp>,
    published: bool,
}

impl Lock {
    pub(in crate::pack) fn acquire(root: &Path, kind: HashKind) -> io::Result<Self> {
        require_directory(root)?;
        let path = root.join("pack");
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let dir = File::from(open(&path, flags, Mode::empty())?);
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = File::from(openat(&dir, LOCK, flags, Mode::from_raw_mode(0o666))?);
        let mut lock = Self {
            kind,
            dir,
            file,
            previous: None,
            published: false,
        };
        lock.previous = target(&path)?;
        if lock.previous.is_some() {
            // Explicit write can repair damaged v1 files, but is not a
            // downgrade path for a different hash, version or index chain.
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let file = File::from(openat(&lock.dir, NAME, flags, Mode::empty())?);
            let mut header = [0; 8];
            if file.metadata()?.len() >= 8 {
                use std::os::unix::fs::FileExt;
                file.read_exact_at(&mut header, 0)?;
                if &header[..4] == b"MIDX"
                    && (header[4..6] != [1, kind.version()] || header[7] != 0)
                {
                    return Err(invalid("refusing to replace unsupported multi-pack-index"));
                }
            }
        }
        check_layout(&path)?;
        Ok(lock)
    }

    // Repack is opt-in: refresh an existing, supported index only. Recovery
    // of damaged metadata requires an explicit multi-pack-index write.
    pub(in crate::pack) fn refresh_needed(&self, root: &Path) -> io::Result<bool> {
        if self.previous.is_none() {
            return Ok(false);
        }
        format::decode(
            &read_file(&root.join("pack").join(NAME), format::limit(self.kind))?,
            self.kind,
        )?;
        Ok(true)
    }

    fn owned(&self) -> io::Result<bool> {
        let lock = statat(&self.dir, LOCK, AtFlags::SYMLINK_NOFOLLOW)?;
        let file = rustix::fs::fstat(&self.file)?;
        Ok(lock.st_dev == file.st_dev && lock.st_ino == file.st_ino && file.st_nlink == 1)
    }

    pub(in crate::pack) fn rebuild(mut self, root: &Path) -> io::Result<usize> {
        let sources = Sources::capture(root)?;
        let names = sources.names()?;
        let mut rows = BTreeMap::new();
        sources.scan(self.kind, |id, location| {
            // First in lexical pack order, independent of readdir and mtime.
            rows.entry(id).or_insert(location);
            Ok(())
        })?;
        if rows.is_empty() {
            return Err(invalid("no packed objects to index"));
        }
        let bytes = format::encode(&names, &rows, self.kind);
        self.file.write_all(&bytes)?;
        self.file.sync_all()?;
        self.publish(root, &sources, &bytes)?;
        Ok(rows.len())
    }

    fn publish(&mut self, root: &Path, sources: &Sources, bytes: &[u8]) -> io::Result<()> {
        let path = root.join("pack");
        let dir = self.dir.metadata()?;
        let live = fs::symlink_metadata(&path)?;
        if live.dev() != dir.dev()
            || live.ino() != dir.ino()
            || sources != &Sources::capture(root)?
            || !self.owned()?
            || read_file(&path.join(LOCK), bytes.len())? != bytes
        {
            return Err(changed());
        }
        check_layout(&path)?;
        if target(&path)? != self.previous || !self.owned()? {
            return Err(changed());
        }
        renameat(&self.dir, LOCK, &self.dir, NAME)?;
        self.published = true;
        self.dir.sync_all()
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if !self.published
            && self.owned().unwrap_or(false)
            && unlinkat(&self.dir, LOCK, AtFlags::empty()).is_ok()
        {
            let _ = self.dir.sync_all();
        }
    }
}

fn check_layout(path: &Path) -> io::Result<()> {
    // Never invalidate or remove incremental indexes or associated bitmaps.
    for entry in fs::read_dir(path)? {
        let name = entry?.file_name();
        if name == "multi-pack-index.d" || name.as_encoded_bytes().starts_with(b"multi-pack-index-")
        {
            return Err(invalid(
                "unsupported incremental multi-pack-index or sidecar",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::blob::Blob;
    use crate::pack::{midx, repack};
    use crate::repository::Repository;

    #[test]
    fn late_replacements_abort_publication_and_preserve_the_other_writer() {
        let temp = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(temp.path()).unwrap();
        let id = repo
            .objects()
            .write_blob(&Blob::new(b"test".to_vec()))
            .unwrap();
        let hash = repack(&repo, &[id].into()).unwrap();
        midx::write(&repo).unwrap();
        let root = repo.git_dir().join("objects");
        let dir = root.join("pack");
        let original = fs::read(dir.join(NAME)).unwrap();
        for name in [format!("pack-{hash}.idx"), NAME.to_owned(), LOCK.to_owned()] {
            let mut lock = Lock::acquire(&root, repo.hash_kind()).unwrap();
            let sources = Sources::capture(&root).unwrap();
            lock.file.write_all(&original).unwrap();
            let path = dir.join(&name);
            let saved = temp.path().join("previous");
            fs::rename(&path, &saved).unwrap();
            fs::write(&path, b"late writer").unwrap();
            assert!(lock.publish(&root, &sources, &original).is_err());
            drop(lock);
            assert_eq!(fs::read(&path).unwrap(), b"late writer");
            if name != LOCK {
                fs::rename(&saved, &path).unwrap();
            } else {
                fs::remove_file(&path).unwrap();
            }
            assert!(!dir.join(LOCK).exists());
            assert_eq!(fs::read(dir.join(NAME)).unwrap(), original);
        }
    }
}
