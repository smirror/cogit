//! Single-reflog transaction for the Git files backend.
use super::*;
use crate::gc::Maintenance;
use std::collections::BTreeSet;

pub(super) fn replace(
    repo: &Repository,
    inspection: &Maintenance,
    name: &str,
    roots: Vec<String>,
    original: &str,
    keep: &str,
) -> io::Result<()> {
    let path = format!("logs/{name}");
    let mut names = BTreeSet::from(["packed-refs".to_owned(), name.to_owned()]);
    names.extend(repo.resolve_ref("HEAD")?.chain);
    names.extend(roots);
    let rewrite = Rewrite::stage(repo, &path, &names, keep)?;
    rewrite.publish(repo, inspection, original, keep)
}

/// Lock the ref(s) as well as the log: native appenders
/// serialize on the ref, not on logs/<name>. Never create missing parents.
struct Rewrite<'a> {
    path: &'a str,
    refs: Vec<RefLock<'a>>,
    staged: RefLock<'a>,
    owned: BTreeSet<std::path::PathBuf>,
}

impl<'a> Rewrite<'a> {
    fn stage(
        repo: &Repository,
        path: &'a str,
        names: &'a BTreeSet<String>,
        keep: &str,
    ) -> io::Result<Self> {
        let mut refs = Vec::new();
        let mut owned = BTreeSet::new();
        for name in names {
            refs.push(RefLock::lock_path(repo, name, false)?);
            owned.insert(repo.git_dir().join(format!("{name}.lock")));
        }
        let mut staged = RefLock::lock_path(repo, path, false)?;
        owned.insert(repo.git_dir().join(format!("{path}.lock")));
        staged
            .file
            .set_permissions(regular(repo, path)?.metadata()?.permissions())?;
        staged.file.write_all(keep.as_bytes())?;
        staged.file.sync_all()?;
        staged.dir.sync_all()?;
        Ok(Self {
            path,
            refs,
            staged,
            owned,
        })
    }

    fn publish(
        mut self,
        repo: &Repository,
        inspection: &Maintenance,
        original: &str,
        keep: &str,
    ) -> io::Result<()> {
        inspection.recheck(repo, &self.owned)?;
        let lock_path = format!("{}.lock", self.path);
        let lock = &mut self.staged;
        let old = verify(repo, self.path, original)?;
        verify(repo, &lock_path, keep)?;
        for guard in &self.refs {
            if !guard.owns_lock()? || guard.file.metadata()?.len() != 0 {
                return Err(changed());
            }
        }
        if !lock.owns_lock()? || !lock.matches(&old, lock.leaf)? {
            return Err(changed());
        }
        // One exchange leaves a whole log on both sides even on interruption.
        // Preserve the original under .lock until the replacement is durable
        // and both copies verify. Never guess how to retire a stale lock.
        exchange(lock)?;
        lock.published = true;
        lock.dir.sync_all()?;
        verify(repo, self.path, keep)?;
        verify(repo, &lock_path, original)?;
        if !lock.matches(&old, &lock.lock)? || !lock.matches(&lock.file, lock.leaf)? {
            return Err(invalid("reflog changed; preserve both copies and inspect"));
        }
        unlinkat(&lock.dir, lock.lock.as_str(), AtFlags::empty())?;
        lock.dir.sync_all()
    }
}

fn verify(repo: &Repository, path: &str, expected: &str) -> io::Result<File> {
    let file = regular(repo, path)?;
    Logs::validate_file(&file)?;
    let mut bytes = Vec::new();
    (&file).take(LIMIT + 1).read_to_end(&mut bytes)?;
    let hash = repo.hash_kind();
    if bytes.len() != expected.len() || hash.digest(&bytes) != hash.digest(expected.as_bytes()) {
        return Err(invalid(
            "reflog checksum mismatch; preserve both copies and inspect",
        ));
    }
    Ok(file)
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn exchange(lock: &RefLock<'_>) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags};
    renameat_with(
        &lock.dir,
        lock.lock.as_str(),
        &lock.dir,
        lock.leaf,
        RenameFlags::EXCHANGE,
    )?;
    Ok(())
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
fn exchange(_: &RefLock<'_>) -> io::Result<()> {
    Err(io::Error::new(
        ErrorKind::Unsupported,
        "atomic log exchange required",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::{commit::Commit, tree::Tree};

    const LOG: &str = "logs/HEAD";

    fn fixture() -> (tempfile::TempDir, Repository, String) {
        let work = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(work.path()).unwrap();
        let who = Signature::new("Test", "test@example.com", "1 +0000").unwrap();
        let tree = repo
            .objects()
            .write(&Object::Tree(Tree::new(vec![]).unwrap()))
            .unwrap();
        let commit = Commit::new(tree, vec![], who.clone(), who.clone(), vec![]).unwrap();
        let id = repo.objects().write(&Object::Commit(commit)).unwrap();
        fs::write(repo.git_dir().join("refs/heads/main"), format!("{id}\n")).unwrap();
        fs::create_dir(repo.git_dir().join("logs")).unwrap();
        let line = format!("{} {id} {}\tfirst\n", repo.hash_kind().zero(), who.as_str());
        fs::write(repo.git_dir().join(LOG), &line).unwrap();
        (work, repo, line)
    }

    #[test]
    fn late_changes_and_bad_staged_bytes_never_replace_a_live_log() {
        for path in [LOG, "logs/HEAD.lock", "HEAD.lock", "refs/tags/late"] {
            let (_work, repo, original) = fixture();
            let inspection = Maintenance::inspect(&repo).unwrap();
            let names = BTreeSet::from(["HEAD".to_owned()]);
            // A same-size edit of the staged log must fail its checksum.
            let keep = if path == "logs/HEAD.lock" {
                original.as_str()
            } else {
                ""
            };
            let staged = Rewrite::stage(&repo, LOG, &names, keep).unwrap();
            let changed = repo.git_dir().join(path);
            if path == "HEAD.lock" {
                fs::remove_file(&changed).unwrap(); // foreign replacement, even if empty
            }
            let late = original.replace("first", "later");
            fs::write(&changed, if path == "HEAD.lock" { "" } else { &late }).unwrap();
            let err = staged
                .publish(&repo, &inspection, &original, keep)
                .unwrap_err();
            if path == "logs/HEAD.lock" {
                assert!(err.to_string().contains("checksum"));
            }
            assert_eq!(
                fs::read_to_string(repo.git_dir().join(LOG)).unwrap(),
                if path == LOG { late } else { original }
            );
            if path == "HEAD.lock" {
                assert!(changed.exists());
            }
        }
    }

    #[test]
    fn stop_after_exchange_keeps_both_logs_and_blocks_maintenance_until_inspected() {
        let (work, repo, original) = fixture();
        let names = BTreeSet::from(["HEAD".to_owned()]);
        let mut staged = Rewrite::stage(&repo, LOG, &names, "").unwrap();
        exchange(&staged.staged).unwrap();
        staged.staged.published = true;
        drop(staged); // interruption before original retirement
        let residue = repo.git_dir().join("logs/HEAD.lock");
        assert!(repo.expire_reflog("HEAD", 2, 0, true).is_err());
        assert!(crate::gc::run(&repo, true).is_err());
        assert_eq!(fs::read_to_string(&residue).unwrap(), original);
        assert_eq!(fs::read(repo.git_dir().join(LOG)).unwrap(), b"");
        // Only the operator can decide to keep the complete published copy.
        fs::rename(residue, work.path().join("preserved")).unwrap();
        assert!(repo
            .expire_reflog("HEAD", 2, 0, true)
            .unwrap()
            .contains("0 of 0"));
        assert_eq!(
            fs::read_to_string(work.path().join("preserved")).unwrap(),
            original
        );
    }
}
