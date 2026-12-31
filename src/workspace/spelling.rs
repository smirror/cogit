//! Detect case-only sibling collisions before starting the journal. A lookup
//! of two absent names in the current worktree cannot tell us if they alias.
use super::{invalid, Repository, Snapshot};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt;

pub(super) fn check(repo: &Repository, index: &Snapshot, writes: &Snapshot) -> io::Result<()> {
    let mut seen = BTreeMap::new();
    for path in index.keys().chain(writes.keys()) {
        let mut parent = &path[..0];
        for component in path.split_inclusive(|&c| c == b'/') {
            let part = component.strip_suffix(b"/").unwrap_or(component);
            let folded = match std::str::from_utf8(part) {
                Ok(name) => name.to_lowercase().into_bytes(),
                Err(_) => part.to_ascii_lowercase(),
            };
            if let Some(previous) = seen.insert((parent, folded), part) {
                if previous != part {
                    // Let the filesystem decide: two names differing only in
                    // case are legitimate on a case-sensitive volume. CoGit
                    // already requires same-volume publication by hard link.
                    let probe = tempfile::tempdir_in(repo.git_dir())?;
                    let first = OsStr::from_bytes(previous);
                    let second = OsStr::from_bytes(part);
                    File::create_new(probe.path().join(first))?;
                    if probe.path().join(second).try_exists()? {
                        return Err(invalid(format!(
                            "checkout names {first:?} and {second:?} collide on this filesystem; use a case-sensitive checkout"
                        )));
                    }
                    probe.close()?;
                }
            }
            parent = &path[..parent.len() + component.len()];
        }
    }
    Ok(())
}
