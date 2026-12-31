//! Only move a retained deletion log when its native location is needed
//! as a directory (or vice versa). Keep it in the scanned logs/refs tree
//! for GC and format conversion. Depth separates e.g. a, a/b and a/b/c.
use super::*;

fn archive(name: &str) -> io::Result<String> {
    let key = format!("refs/cogit/deleted/{}/{name}", name.matches('/').count());
    validate(&key)?;
    Ok(format!("logs/{key}"))
}

fn local(name: &str) -> bool {
    name.starts_with("refs/heads/") || name.starts_with("refs/tags/")
}

pub(super) fn read(repo: &Repository, name: &str) -> io::Result<File> {
    match regular(repo, &format!("logs/{name}")) {
        Err(e)
            if local(name)
                && matches!(
                    e.kind(),
                    ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::IsADirectory
                ) =>
        {
            regular(repo, &archive(name)?)
        }
        result => result,
    }
}

// A native log for a missing ref need not be ours to move. Require a
// complete final deletion record, and never overwrite a second history.
fn deleted(repo: &Repository, path: &str) -> io::Result<File> {
    let file = regular(repo, path)?;
    if !Logs::check_append(&file, repo.hash_kind())? {
        return Err(invalid("conflicting reflog is not a deletion"));
    }
    Ok(file)
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn relocate(repo: &Repository, from: &str, to: &str) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags};
    let src = RefLock::lock_path(repo, from, false)?;
    let dst = RefLock::acquire_path(repo, to)?;
    let file = deleted(repo, from)?;
    if !src.matches(&file, src.leaf)? || !src.owns_lock()? || !dst.owns_lock()? {
        return Err(changed());
    }
    renameat_with(
        &src.dir,
        src.leaf,
        &dst.dir,
        dst.leaf,
        RenameFlags::NOREPLACE,
    )?;
    dst.dir.sync_all()?;
    src.dir.sync_all()
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
fn relocate(_: &Repository, _: &str, _: &str) -> io::Result<()> {
    Err(invalid("exclusive rename required"))
}

pub(in crate::refs) fn prepare_slot(repo: &Repository, name: &str, apply: bool) -> io::Result<()> {
    if !local(name) {
        return Logs::preflight(repo, name);
    }
    let path = format!("logs/{name}");
    let saved = archive(name)?;
    let restore = match deleted(repo, &saved) {
        Ok(_) => {
            check_unlocked(repo, &saved)?;
            true
        }
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let (dirs, files) = match regular(repo, &path) {
        Ok(_) if restore => return Err(invalid("two histories for the same ref")),
        Ok(_) => return Logs::preflight(repo, name),
        Err(e) if e.kind() == ErrorKind::IsADirectory => subtree(repo, &path)?,
        Err(e) if e.kind() == ErrorKind::NotADirectory => {
            let mut ancestor = path.as_str();
            loop {
                ancestor = ancestor.rsplit_once('/').ok_or_else(changed)?.0;
                match regular(repo, ancestor) {
                    Ok(_) => break (vec![], vec![ancestor.to_owned()]),
                    Err(e) if e.kind() == ErrorKind::NotADirectory => (),
                    Err(e) => return Err(e),
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => (vec![], vec![]),
        Err(e) => return Err(e),
    };
    if !dirs.is_empty() || files.is_empty() {
        check_unlocked(repo, &path)?;
    }
    let mut moves = Vec::new();
    for source in files {
        let other = source
            .strip_prefix("logs/")
            .filter(|n| local(n))
            .ok_or_else(changed)?;
        let dest = archive(other)?;
        check_unlocked(repo, other)?;
        check_unlocked(repo, &source)?;
        deleted(repo, &source)?;
        if !matches!(regular(repo, &dest), Err(e) if e.kind() == ErrorKind::NotFound) {
            return Err(invalid("archived reflog already exists"));
        }
        check_unlocked(repo, &dest)?;
        moves.push((source, dest));
    }
    if apply {
        for (src, dst) in moves {
            // Native appenders serialize on the reference, not its log.
            let _guard = RefLock::acquire(repo, src.strip_prefix("logs/").unwrap())?;
            relocate(repo, &src, &dst)?;
        }
        remove_dirs(repo, dirs)?;
        if restore {
            relocate(repo, &saved, &path)?;
        }
    }
    Ok(())
}
