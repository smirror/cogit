use crate::index::{self, invalid, IndexLock};
use crate::repository::Repository;
use crate::{snapshot, work};
use std::io;
use std::path::PathBuf;

pub fn add(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    let _guard = crate::workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let old = index::read(repo)?;
    let mut next = old.clone();
    let mut selected = inputs
        .iter()
        .map(|p| work::relative(repo, p))
        .collect::<io::Result<Vec<_>>>()?;
    if selected.is_empty() {
        selected.push(Vec::new());
    }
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

pub fn rm(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
    use crate::workspace::{Movement, Workspace};
    let ws = Workspace::begin(repo)?;
    let head = snapshot::head(repo)?;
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
