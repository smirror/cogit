use crate::index::{self, invalid, IndexLock};
use crate::repository::Repository;
use crate::{snapshot, work};
use std::io;
use std::path::PathBuf;

pub fn add(repo: &Repository, inputs: &[PathBuf]) -> io::Result<()> {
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
    let lock = IndexLock::acquire(repo)?;
    let old = index::read(repo)?;
    let head = snapshot::head(repo)?;
    let mut next = old.clone();
    let mut remove = Vec::new();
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
            remove.push((path, tracked));
        }
    }
    let mut done = 0;
    let result = (|| {
        for (path, file) in &remove {
            work::remove(repo, path, *file)?;
            done += 1;
        }
        lock.publish(&old, &next)
    })();
    if result.is_err() {
        for (path, file) in remove[..done].iter().rev() {
            work::create(repo, path, *file)?;
        }
    }
    result
}
