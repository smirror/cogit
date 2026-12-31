//! An unpublished directory may be discarded, never a replacement at its name.
use crate::index::invalid;
use crate::repository::reserved_component;
use rustix::fs::{self as at, AtFlags, Dir, FileType, OFlags};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub(crate) struct Staging {
    temp: Option<tempfile::TempDir>,
    pin: File,
}

impl Staging {
    pub fn new(parent: &Path, prefix: &str) -> io::Result<Self> {
        let temp = tempfile::Builder::new()
            .prefix(prefix)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)?;
        let pin = File::open(temp.path())?;
        Ok(Self {
            temp: Some(temp),
            pin,
        })
    }

    pub fn path(&self) -> &Path {
        self.temp.as_ref().unwrap().path()
    }

    pub fn check(&self) -> io::Result<()> {
        let original = self.pin.metadata()?;
        let current = fs::symlink_metadata(self.path())?;
        if (original.dev(), original.ino()) != (current.dev(), current.ino()) {
            return Err(invalid("staging directory replaced"));
        }
        Ok(())
    }

    pub fn keep(mut self) -> PathBuf {
        self.temp.take().unwrap().keep()
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.temp.is_some() && self.check().is_err() {
            // The original may have been moved elsewhere. Do not guess where.
            if let Some(temp) = self.temp.take() {
                let _ = temp.keep();
            }
        }
    }
}

/// Hold the destination parent open from preflight through exclusive rename.
pub(crate) struct Destination {
    path: PathBuf,
    dir: File,
    operation: &'static str,
}

impl Destination {
    pub fn new(source: &Path, requested: &Path, operation: &'static str) -> io::Result<Self> {
        let name = requested
            .file_name()
            .ok_or_else(|| invalid("expected a new directory name"))?;
        let parent = requested
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let path = parent.canonicalize()?.join(name);
        let dir = File::open(path.parent().unwrap())?;
        let root = fs::metadata(source)?;
        // A differently cased path on a folding filesystem can name the same
        // directory without having the source path as a byte prefix.
        for ancestor in path.ancestors().skip(1) {
            let meta = fs::metadata(ancestor)?;
            if (root.dev(), root.ino()) == (meta.dev(), meta.ino()) {
                return Err(invalid(format!(
                    "{operation} destination is inside the source"
                )));
            }
        }
        if path.starts_with(source)
            || path
                .iter()
                .any(|p| reserved_component(p.as_encoded_bytes()))
        {
            return Err(invalid(
                "destination must be outside the source and repository metadata",
            ));
        }
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self {
                path,
                dir,
                operation,
            }),
            Err(e) => Err(e),
            Ok(_) => Err(invalid(format!("{operation} destination already exists"))),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn parent(&self) -> io::Result<&Path> {
        let parent = self.path.parent().unwrap();
        let held = self.dir.metadata()?;
        let current = fs::symlink_metadata(parent)?;
        if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
            return Err(invalid(format!(
                "source or destination parent changed during {}",
                self.operation
            )));
        }
        Ok(parent)
    }

    pub fn stage(&self, prefix: &str) -> io::Result<Staging> {
        Staging::new(self.parent()?, prefix)
    }

    pub fn publish(
        &self,
        mut stage: Staging,
        recheck: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        stage.check()?;
        sync_tree(&stage.pin, self.operation, 0)?;
        // init created .cogit with normal mkdir permissions inside the private
        // checkout. Reuse its masked access bits without touching process umask.
        let mode = if self.operation == "conversion" {
            let meta = at::statat(&stage.pin, ".cogit", AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(meta.st_mode) != FileType::Directory {
                return Err(invalid("expected converted repository metadata directory"));
            }
            Some(at::Mode::from_raw_mode(meta.st_mode & 0o777))
        } else {
            None
        };
        recheck()?;
        self.parent()?;
        stage.check()?;
        publish(&self.dir, stage.path(), &self.path)?;
        let _ = stage.temp.take().unwrap().keep();
        // Only the published inode may become accessible to other users.
        if let Some(mode) = mode {
            at::fchmod(&stage.pin, mode)
                .map_err(io::Error::from)
                .and_then(|()| stage.pin.sync_all())
                .map_err(|e| io::Error::other(format!(
                    "conversion published but permissions update failed; inspect the destination: {e}"
                )))?;
        }
        self.dir.sync_all().map_err(|e| {
            io::Error::other(format!(
                "{} published but directory sync failed; inspect the destination: {e}",
                self.operation
            ))
        })
    }
}

// Walk from the staging pin, including repository metadata. Only individual
// entry names need to fit in a system call, not the full checkout path.
fn sync_tree(dir: &File, operation: &str, depth: usize) -> io::Result<()> {
    if depth >= crate::snapshot::MAX_DEPTH {
        return Err(invalid("directory nesting limit exceeded"));
    }
    for item in Dir::read_from(dir)? {
        let item = item?;
        let name = item.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        let stat = at::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => flags |= OFlags::DIRECTORY,
            FileType::RegularFile => (),
            _ => {
                return Err(invalid(match operation {
                    "conversion" => "unexpected entry in converted repository",
                    _ => "unexpected entry in cloned repository",
                }))
            }
        }
        let child = File::from(at::openat(dir, name, flags, at::Mode::empty())?);
        let held = at::fstat(&child)?;
        if (held.st_dev, held.st_ino) != (stat.st_dev, stat.st_ino) {
            return Err(invalid("staging entry replaced"));
        }
        if flags.contains(OFlags::DIRECTORY) {
            sync_tree(&child, operation, depth + 1)?;
        } else {
            child.sync_all()?;
        }
    }
    dir.sync_all()
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn publish(parent: &File, staged: &Path, dest: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags};
    renameat_with(
        parent,
        staged.file_name().unwrap(),
        parent,
        dest.file_name().unwrap(),
        RenameFlags::NOREPLACE,
    )?;
    Ok(())
}
#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
fn publish(_: &File, _: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "exclusive rename required",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_stays_private_through_recheck() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let dest = Destination::new(source.path(), &root.path().join("out"), "conversion").unwrap();
        let stage = dest.stage(".cogit-convert-").unwrap();
        let path = stage.path().to_owned();
        fs::create_dir(path.join(".cogit")).unwrap();
        dest.publish(stage, || {
            assert_eq!(fs::metadata(&path)?.mode() & 0o077, 0);
            assert!(!dest.path().exists());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn publishes_checkout_longer_than_a_single_path_argument() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let dest = Destination::new(source.path(), &root.path().join("clone"), "clone").unwrap();
        let stage = dest.stage(".cogit-clone-").unwrap();
        let name = "d".repeat(245);
        let mut dir = stage.pin.try_clone().unwrap();
        for _ in 0..17 {
            at::mkdirat(&dir, name.as_str(), at::Mode::from_raw_mode(0o700)).unwrap();
            dir = at::openat(
                &dir,
                name.as_str(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
                at::Mode::empty(),
            )
            .unwrap()
            .into();
        }
        let leaf = at::openat(
            &dir,
            "tracked",
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY,
            at::Mode::from_raw_mode(0o600),
        )
        .unwrap();
        dest.publish(stage, || Ok(())).unwrap();
        assert!(dest.path().is_dir());
        assert_eq!(at::fstat(&leaf).unwrap().st_nlink, 1);
        root.close().unwrap();
    }

    #[test]
    fn symlink_aborts_publication_and_only_staging_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let dest = Destination::new(source.path(), &root.path().join("clone"), "clone").unwrap();
        let stage = dest.stage(".cogit-clone-").unwrap();
        let target = source.path().join("tracked");
        fs::write(&target, b"keep").unwrap();
        fs::create_dir(stage.path().join("nested")).unwrap();
        std::os::unix::fs::symlink(&target, stage.path().join("nested/link")).unwrap();
        let error = dest.publish(stage, || Ok(())).unwrap_err();
        assert_eq!(error.to_string(), "unexpected entry in cloned repository");
        assert_eq!(fs::read(target).unwrap(), b"keep");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn interrupted_publication_discards_only_the_private_checkout() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let dest = Destination::new(source.path(), &root.path().join("clone"), "clone").unwrap();
        let stage = dest.stage(".cogit-clone-").unwrap();
        fs::write(stage.path().join("tracked"), b"contents").unwrap();
        let error = dest
            .publish(stage, || Err(io::ErrorKind::Interrupted.into()))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn displaced_staging_and_late_destination_are_never_deleted() {
        let root = tempfile::tempdir().unwrap();
        let stage = Staging::new(root.path(), "test-").unwrap();
        let original = stage.path().to_owned();
        let replacement = root.path().join("late");
        fs::create_dir(&replacement).unwrap();
        let parent = File::open(root.path()).unwrap();
        assert!(publish(&parent, &original, &replacement).is_err());
        assert!(replacement.is_dir());
        std::os::unix::fs::symlink(&replacement, original.join("link")).unwrap();
        fs::rename(&original, root.path().join("moved")).unwrap();
        fs::create_dir(&original).unwrap();
        fs::write(original.join("foreign"), b"keep").unwrap();
        assert!(stage.check().is_err());
        // The pin still sees the link in the moved tree, not the clean replacement.
        let error = sync_tree(&stage.pin, "conversion", 0).unwrap_err();
        assert_eq!(
            error.to_string(),
            "unexpected entry in converted repository"
        );
        drop(stage);
        assert_eq!(fs::read(original.join("foreign")).unwrap(), b"keep");
    }
}
