//! Build a single-branch checkout privately. Only the final rename is visible
//! at the requested path, so no workspace recovery journal is needed.
use super::peer::Peer;
use super::{receive, validate_branch, Upload};
use crate::gc::Maintenance;
use crate::index::{self, invalid};
use crate::object::ObjectId;
use crate::refs::Transaction;
use crate::repository::{RefFormat, Repository};
use crate::staging_dir::Destination;
use crate::{snapshot, work};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

fn checkout(repo: &Repository, branch: &str, tip: Option<ObjectId>) -> io::Result<()> {
    let target = format!("refs/heads/{branch}");
    if !repo.reftable()? {
        // Initialize the private symref before making a real movement. Never
        // lock both the placeholder `main` and (say) `Main` on a folding FS,
        // or log a zero-to-zero movement for an unborn HEAD.
        let mut head = tempfile::NamedTempFile::new_in(repo.git_dir())?;
        writeln!(head, "ref: {target}")?;
        head.persist(repo.git_dir().join("HEAD"))?;
        if let Some(id) = tip {
            repo.update_ref("HEAD", id, None)?;
        }
    } else {
        let mut before = repo.resolve_ref("HEAD")?.values();
        before.insert(target.clone(), None);
        let mut after = before.clone();
        after.insert("HEAD".into(), Some(format!("ref: {target}")));
        after.insert(target.clone(), tip.map(|id| id.to_string()));
        if before != after {
            Transaction::lock(repo, &before, &after)?.publish(&before, &after)?;
        }
    }
    let head = repo.resolve_ref("HEAD")?;
    if head.target() != target || head.id != tip {
        return Err(invalid("clone HEAD differs from the selected branch"));
    }
    let files = snapshot::from_tip(repo, tip)?;
    let index = index::encode_for(repo.hash_kind(), &files)?;
    File::create_new(repo.git_dir().join("index"))?.write_all(&index)?;
    for (path, entry) in &files {
        work::create(repo, path, *entry)?;
    }
    if index::read_for_update(repo)? != files || work::paths(repo)?.iter().ne(files.keys()) {
        return Err(invalid("clone checkout differs from its index"));
    }
    for (path, entry) in files {
        if work::file(repo, &path)?.map(|(actual, _)| actual) != Some(entry) {
            return Err(invalid("clone checkout differs from its index"));
        }
    }
    Ok(())
}

pub fn clone(
    path: &Path,
    destination: &Path,
    branch: Option<&str>,
    refs: Option<RefFormat>,
) -> io::Result<Vec<u8>> {
    let peer = Peer::open(path)?;
    let dest = Destination::new(&peer.0, destination, "clone")?;
    let remote = Upload::open(&peer)?;
    let selected = branch
        .or(remote.default.as_deref())
        .ok_or_else(|| invalid("remote has no default branch; specify a branch"))?
        .to_owned();
    validate_branch(&selected)?;
    let unborn = branch.is_none() && remote.branches.is_empty() && remote.head.is_none();
    if !unborn && !remote.branches.contains_key(&selected) {
        return Err(invalid("unknown remote branch; specify an existing branch"));
    }

    let stage = dest.stage(".cogit-clone-")?;
    let (repo, _) = Repository::init_with_formats(stage.path(), refs, Some(remote.hash))?;
    let tip = if unborn {
        remote.session.finish()?;
        None
    } else {
        Some(receive(&repo, remote, &selected)?)
    };
    checkout(&repo, &selected, tip)?;
    let store = Maintenance::inspect(&repo)?;
    dest.publish(stage, || store.recheck(&repo, &BTreeSet::new()))?;
    Ok(format!("Cloned {selected} into {}.\n", dest.path().display()).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unborn_checkout_has_a_valid_store_without_a_tip() {
        for format in [RefFormat::Files, RefFormat::Reftable] {
            let dir = tempfile::tempdir().unwrap();
            let (repo, _) = Repository::init_with_format(dir.path(), Some(format)).unwrap();
            checkout(&repo, "future", None).unwrap();
            let head = repo.resolve_ref("HEAD").unwrap();
            assert_eq!(head.target(), "refs/heads/future");
            assert_eq!(head.id, None);
            Maintenance::inspect(&repo).unwrap();
        }
    }
}
