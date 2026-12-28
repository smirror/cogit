use crate::index::{self, invalid, IndexLock, Snapshot};
use crate::object::blob::Blob;
use crate::repository::Repository;
use crate::{snapshot, work};
use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;

fn selection(repo: &Repository, inputs: &[PathBuf]) -> io::Result<Vec<Vec<u8>>> {
    let mut selected = inputs
        .iter()
        .map(|p| work::relative(repo, p))
        .collect::<io::Result<Vec<_>>>()?;
    if selected.is_empty() {
        selected.push(Vec::new());
    }
    Ok(selected)
}

/// Real staged content from older cogit or native Git must not be replaced by
/// a newer worktree version. Intent entries only register names, not content.
pub fn has_picks(head: &Snapshot, index: &Snapshot) -> bool {
    index
        .iter()
        .any(|(path, item)| !item.intent && head.get(path) != Some(item))
}

pub fn track(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    let _guard = crate::workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let old = index::read(repo)?;
    let before = repo.resolve_ref("HEAD")?;
    let head = snapshot::from_tip(repo, before.id)?;
    if !head.is_empty() && !repo.git_dir().join("index").try_exists()? {
        return Err(invalid(
            "missing index; refusing to forget previously tracked files",
        ));
    }
    if has_picks(&head, &old) {
        return Err(invalid(
            "finish existing picks with 'cogit commit -m <message>' or unpick them first",
        ));
    }
    let paths = work::paths(repo)?;
    let ignore = work::Ignore::load(repo)?;
    let empty = Blob::new(Vec::new());
    let empty_id = empty.object_id();
    let mut next = old.clone();
    for prefix in selection(repo, inputs)? {
        let mut found = false;
        for path in paths.iter().filter(|p| work::within(p, &prefix)) {
            if !head.contains_key(path) && !old.contains_key(path) && ignore.matches(path) {
                continue;
            }
            found = true;
            if !next.contains_key(path) {
                let intent = work::intent(repo, path, empty_id)?;
                next.insert(path.clone(), head.get(path).copied().unwrap_or(intent));
            }
        }
        if !found && !prefix.is_empty() {
            return Err(invalid(format!(
                "no matching non-ignored file: {:?}",
                String::from_utf8_lossy(&prefix)
            )));
        }
    }
    if next == old {
        return Ok(());
    }
    let _refs = crate::refs::LockedHead::acquire(repo, &before, None)?;
    if next.values().any(|item| item.intent) {
        repo.objects().write_blob(&empty)?;
    }
    lock.publish(&old, &next)
}

/// Remove names from the next snapshot, never files from the worktree.
pub fn forget(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    if inputs.is_empty() {
        return Err(invalid("specify paths to forget"));
    }
    let _guard = crate::workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let old = index::read(repo)?;
    let before = repo.resolve_ref("HEAD")?;
    let head = snapshot::from_tip(repo, before.id)?;
    let mut next = old.clone();
    for prefix in selection(repo, inputs)? {
        let mut found = false;
        for (path, item) in old.iter().filter(|(p, _)| work::within(p, &prefix)) {
            if !item.intent && head.get(path) != Some(item) {
                return Err(invalid(
                    "path has picked content; save or unpick it before forget",
                ));
            }
            next.remove(path);
            found = true;
        }
        if !found {
            return Err(invalid(format!(
                "not tracked: {:?}",
                String::from_utf8_lossy(&prefix)
            )));
        }
    }
    let _refs = crate::refs::LockedHead::acquire(repo, &before, None)?;
    lock.publish(&old, &next)
}

/// Build the commit from HEAD and the selected paths, and update just those
/// entries in the index. Other tracked edits and pending registrations survive.
pub fn prepare_save(
    repo: &Repository,
    head: &Snapshot,
    index: &Snapshot,
    inputs: &[PathBuf],
) -> io::Result<(Snapshot, Snapshot)> {
    let mut selected = BTreeSet::new();
    for prefix in selection(repo, inputs)? {
        let mut found = false;
        for path in head
            .keys()
            .chain(index.keys())
            .filter(|p| work::within(p, &prefix))
        {
            selected.insert(path);
            found = true;
        }
        if !found && !prefix.is_empty() {
            return Err(invalid(format!(
                "not tracked: {:?}; run 'cogit track <path>' first",
                String::from_utf8_lossy(&prefix)
            )));
        }
    }
    let mut saved = head.clone();
    let mut next = index.clone();
    for path in selected {
        if let Some(entry) = index.get(path) {
            if let Some((current, blob)) = work::file(repo, path)? {
                if head.get(path) != Some(&current) {
                    repo.objects().write_blob(&blob)?;
                }
                saved.insert(path.clone(), current);
                next.insert(path.clone(), current);
                continue;
            }
            if entry.intent {
                return Err(invalid(format!(
                    "new tracked file {:?} is missing; restore it or run 'cogit forget <path>'",
                    String::from_utf8_lossy(path)
                )));
            }
        }
        // Missing tracked file or a deliberate `forget`. Never read a forgotten file.
        saved.remove(path);
        next.remove(path);
    }
    Ok((saved, next))
}

pub fn add(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    let _guard = crate::workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let old = index::read(repo)?;
    let mut next = old.clone();
    let selected = selection(repo, inputs)?;
    let paths = work::paths(repo)?;
    let ignore = work::Ignore::load(repo)?;
    for prefix in selected {
        let mut found = false;
        for path in old.keys().filter(|p| work::within(p, &prefix)) {
            found = true;
            if !paths.contains(path) {
                if paths.iter().any(|p| work::within(path, p)) {
                    return Err(invalid(
                        "parent replaced by file or symlink; stage its removal first",
                    ));
                }
                next.remove(path);
            }
        }
        for path in paths.iter().filter(|p| work::within(p, &prefix)) {
            if !old.contains_key(path) && ignore.matches(path) {
                continue;
            }
            let (tracked, blob) =
                work::file(repo, path)?.ok_or_else(|| invalid("file disappeared while staging"))?;
            repo.objects().write_blob(&blob)?;
            next.insert(path.clone(), tracked);
            found = true;
        }
        if !found && !prefix.is_empty() {
            return Err(invalid(format!(
                "no matching non-ignored path: {:?}",
                String::from_utf8_lossy(&prefix)
            )));
        }
    }
    lock.publish(&old, &next)
}

/// Reset just the selected index entries to HEAD (empty before the first save).
/// Both sides matter: a picked deletion exists only in HEAD, a new file only in the index.
pub fn unpick(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    let _guard = crate::workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let old = index::read(repo)?;
    let before = repo.resolve_ref("HEAD")?;
    let head = snapshot::from_tip(repo, before.id)?;
    let mut next = old.clone();
    for prefix in selection(repo, inputs)? {
        let mut found = false;
        for path in old.keys().filter(|p| work::within(p, &prefix)) {
            next.remove(path);
            found = true;
        }
        for (path, entry) in head.iter().filter(|(p, _)| work::within(p, &prefix)) {
            next.insert(path.clone(), *entry);
            found = true;
        }
        if !found && !prefix.is_empty() {
            return Err(invalid(format!(
                "no picked or tracked path: {:?}",
                String::from_utf8_lossy(&prefix)
            )));
        }
    }
    if old == next {
        return Ok(());
    }
    let _refs = crate::refs::LockedHead::acquire(repo, &before, None)?;
    lock.publish(&old, &next)
}

pub fn rm(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    use crate::workspace::{Movement, Workspace};
    let ws = Workspace::begin(repo)?;
    let head = snapshot::from_tip(repo, ws.head.id)?;
    let mut next = ws.index.clone();
    let mut remove = index::Snapshot::new();
    for input in inputs {
        let path = work::relative(repo, input)?;
        let tracked = next
            .remove(&path)
            .ok_or_else(|| invalid("rm expects a tracked file"))?;
        if head.get(&path) != Some(&tracked) {
            return Err(invalid("staged changes; commit them before rm"));
        }
        if let Some((actual, _)) = work::file(repo, &path)? {
            if actual != tracked {
                return Err(invalid("unstaged changes; save the file before rm"));
            }
            remove.insert(path, tracked);
        }
    }
    ws.apply(next, remove, index::Snapshot::new(), Movement::Stay)
}
