//! A files-backend rename must carry the log in both replay directions.
use super::*;

// As in reftable, recognize a move by its logical values, not its storage
// (loose or packed) or the direction of the workspace operation.
pub(in crate::refs) fn branches<'a>(
    before: &'a Values,
    after: &Values,
) -> Option<(&'a str, &'a str)> {
    let (src, tip) = before
        .iter()
        .find(|(n, v)| n.starts_with("refs/heads/") && v.is_some() && after[*n].is_none())?;
    let dst = before
        .keys()
        .find(|n| n.starts_with("refs/heads/") && before[*n].is_none() && &after[*n] == tip)?;
    Some((src, dst))
}

fn vacant(repo: &Repository, dst: &str) -> io::Result<()> {
    match regular(repo, &format!("logs/{dst}")) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(_) => Err(invalid(
            "destination reflog already exists; preserve it and inspect",
        )),
    }
}

impl Logs<'_> {
    pub(in crate::refs) fn preview_rename(
        repo: &Repository,
        before: &Values,
        after: &Values,
    ) -> io::Result<()> {
        if let Some((_, dst)) = branches(before, after) {
            vacant(repo, dst)?;
        }
        Ok(())
    }

    // Publish the complete copy while both refs are still locked. A late
    // failure can leave two copies, never a published tip without its history.
    pub(in crate::refs) fn publish_rename(&self) -> io::Result<()> {
        if let Some(rename) = &self.rename {
            let dst = &rename.dst;
            if !dst.owns_lock()? || !rename.src.owns_lock()? {
                return Err(changed());
            }
            rustix::fs::linkat(
                &dst.dir,
                dst.lock.as_str(),
                &dst.dir,
                dst.leaf,
                AtFlags::empty(),
            )?;
            unlinkat(&dst.dir, dst.lock.as_str(), AtFlags::empty())?;
            dst.dir.sync_all()?;
        }
        Ok(())
    }
}

pub(super) struct Rename<'a> {
    src: RefLock<'a>,
    dst: RefLock<'a>,
    original: Option<(File, u64)>,
}

fn lock<'a>(repo: &Repository, name: &'a str) -> io::Result<RefLock<'a>> {
    let path = format!("logs/{name}");
    let (dir, _) = path_parent(repo, &path, true)?;
    RefLock::lock_in(dir, name.rsplit('/').next().unwrap(), &path)
}

impl<'a> Rename<'a> {
    pub(super) fn stage(
        repo: &Repository,
        src: &'a str,
        dst: &'a str,
        line: &str,
    ) -> io::Result<Self> {
        let source = lock(repo, src)?;
        let mut staged = lock(repo, dst)?;
        vacant(repo, dst)?;
        let original = match regular(repo, &format!("logs/{src}")) {
            Ok(mut file) => {
                Logs::check_append(&file, repo.hash_kind())?;
                let meta = file.metadata()?;
                if meta.len() + line.len() as u64 > LIMIT {
                    return Err(invalid("renamed reflog would be oversized"));
                }
                staged.file.set_permissions(meta.permissions())?;
                // Preserve native messages, including non-UTF-8 bytes.
                io::Seek::rewind(&mut file)?;
                if io::copy(&mut (&file).take(meta.len()), &mut staged.file)? != meta.len() {
                    return Err(changed());
                }
                Some((file, meta.len()))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        staged.file.write_all(line.as_bytes())?;
        staged.file.sync_all()?;
        Ok(Self {
            src: source,
            dst: staged,
            original,
        })
    }

    pub(super) fn retire(self) -> io::Result<()> {
        if let Some((file, len)) = self.original {
            if !self.src.owns_lock()?
                || !self.src.matches(&file, self.src.leaf)?
                || file.metadata()?.len() != len
                || !self.dst.matches(&self.dst.file, self.dst.leaf)?
            {
                return Err(changed());
            }
            self.src.remove()?;
            self.src.dir.sync_all()?;
        }
        Ok(())
    }
}
