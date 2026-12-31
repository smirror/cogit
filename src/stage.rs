use crate::index::{self, invalid, Snapshot};
use crate::object::{blob::Blob, ObjectId};
use crate::repository::Repository;
use crate::workspace::{Movement, Workspace};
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
    let ws = Workspace::begin(repo)?;
    let old = ws.index.clone();
    let head = snapshot::from_tip(repo, ws.head.id)?;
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
    let selected = selection(repo, inputs)?;
    let ignore = work::Ignore::load(repo)?;
    let paths = work::staging_paths(repo, &selected, &old, &ignore)?;
    index::check_aliases(repo, &old, &paths)?;
    let empty = Blob::new(Vec::new());
    let empty_id = empty.object_id_for(repo.hash_kind());
    let mut next = old.clone();
    for prefix in selected {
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
    if next.values().any(|item| item.intent) {
        repo.objects().write_blob(&empty)?;
    }
    ws.stage(next, "track")
}

/// Remove names from the next snapshot, never files from the worktree.
pub fn forget(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    if inputs.is_empty() {
        return Err(invalid("specify paths to forget"));
    }
    let ws = Workspace::begin(repo)?;
    let old = &ws.index;
    let head = snapshot::from_tip(repo, ws.head.id)?;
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
    ws.stage(next, "forget")
}

pub struct SavePlan {
    pub tree: ObjectId,
    pub next: Snapshot,
    pub legacy: bool,
}

pub fn plan_save(
    repo: &Repository,
    tip: Option<ObjectId>,
    index: &Snapshot,
    paths: &[PathBuf],
    index_only: bool,
) -> io::Result<SavePlan> {
    let (parent, verified) = snapshot::for_save(repo, tip)?;
    if !parent.is_empty() && !repo.git_dir().join("index").try_exists()? {
        return Err(invalid("missing index; refusing to record deletions"));
    }
    let legacy = index_only || has_picks(&parent, index);
    if legacy {
        if !paths.is_empty() || index.values().any(|entry| entry.intent) {
            return Err(invalid("cannot mix picked content and tracking; review 'cogit diff --cached' and unpick first"));
        }
        if *index == parent {
            return Err(invalid("nothing picked; review 'cogit status' and use 'cogit pick <path>' to select a version"));
        }
        let tree = snapshot::write_tree(repo, index)?;
        return Ok(SavePlan {
            tree,
            next: index.clone(),
            legacy,
        });
    }
    let mut dirty = BTreeSet::new();
    let (files, next) = prepare(repo, parent, index, paths, &mut dirty)?;
    if dirty.is_empty() {
        return Err(invalid(
            "no tracked changes to save; use 'cogit track <path>' for new files",
        ));
    }
    let tree = verified.write(repo, &files, &dirty)?;
    Ok(SavePlan { tree, next, legacy })
}

fn mark_parents(dirty: &mut BTreeSet<Vec<u8>>, path: &[u8]) {
    for (at, byte) in path.iter().enumerate().rev() {
        if *byte == b'/' && !dirty.insert(path[..=at].to_vec()) {
            return;
        }
    }
    dirty.insert(Vec::new());
}

/// Build the commit from HEAD and the selected paths, and update just those
/// entries in the index. Other tracked edits and pending registrations survive.
pub fn prepare_save(
    repo: &Repository,
    head: &Snapshot,
    index: &Snapshot,
    inputs: &[PathBuf],
) -> io::Result<(Snapshot, Snapshot)> {
    prepare(repo, head.clone(), index, inputs, &mut BTreeSet::new())
}

fn prepare(
    repo: &Repository,
    mut saved: Snapshot,
    index: &Snapshot,
    inputs: &[PathBuf],
    dirty: &mut BTreeSet<Vec<u8>>,
) -> io::Result<(Snapshot, Snapshot)> {
    let mut selected = BTreeSet::new();
    for prefix in selection(repo, inputs)? {
        let mut found = false;
        for map in [&saved, index] {
            if map.contains_key(&prefix) {
                selected.insert(prefix.clone());
                found = true;
            }
            let mut dir = prefix.clone();
            if !dir.is_empty() {
                dir.push(b'/');
            }
            for (path, _) in map
                .range(dir.clone()..)
                .take_while(|(p, _)| p.starts_with(&dir))
            {
                selected.insert(path.clone());
                found = true;
            }
        }
        if !found && !prefix.is_empty() {
            return Err(invalid(format!(
                "not tracked: {:?}; run 'cogit track <path>' first",
                String::from_utf8_lossy(&prefix)
            )));
        }
    }
    let mut next = index.clone();
    let skipped = index::skipped(repo)?;
    let mut spellings = work::Spellings::default();
    for path in &selected {
        if skipped.contains(path) {
            if selected.len() == 1 && !inputs.is_empty() {
                return Err(invalid(
                    "skipped path; run cogit sparse-checkout disable first",
                ));
            }
            continue;
        }
        if let Some(entry) = index.get(path) {
            if let Some((current, blob)) = work::file(repo, path)? {
                spellings.check(repo, path)?;
                if saved.get(path) != Some(&current) {
                    repo.objects().write_blob(&blob)?;
                    mark_parents(dirty, path);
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
        if saved.remove(path).is_some() {
            mark_parents(dirty, path);
        }
        next.remove(path);
    }
    Ok((saved, next))
}

pub fn add(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    let old = &ws.index;
    let mut next = old.clone();
    let selected = selection(repo, inputs)?;
    let ignore = work::Ignore::load(repo)?;
    let paths = work::staging_paths(repo, &selected, old, &ignore)?;
    index::check_aliases(repo, old, &paths)?;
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
    ws.stage(next, "pick")
}

/// Reset just the selected index entries to HEAD (empty before the first save).
/// Both sides matter: a picked deletion exists only in HEAD, a new file only in the index.
pub fn unpick(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    let old = &ws.index;
    let head = snapshot::from_tip(repo, ws.head.id)?;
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
    ws.stage(next, "unpick")
}

pub fn rm(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    let head = snapshot::from_tip(repo, ws.head.id)?;
    let mut next = ws.index.clone();
    let mut remove = index::Snapshot::new();
    for input in inputs {
        let path = work::relative(repo, input)?;
        let tracked = next
            .remove(&path)
            .ok_or_else(|| invalid("rm expects a tracked file"))?;
        if tracked.intent {
            return Err(invalid(
                "newly tracked file; use 'cogit forget <path>' to stop tracking it without deleting it",
            ));
        }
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
    ws.apply(next, remove, index::Snapshot::new(), Movement::Stay, "rm")
}
