//! One-way publication of a verified copy. Never mutate the source's format
//! declaration: old and new object namespaces cannot share an index or cursor.
mod objects;

use crate::gc::Maintenance;
use crate::index::{self, invalid, Snapshot};
use crate::object::{HashKind, ObjectId};
use crate::repository::{reserved_component, Repository};
use crate::staging_dir::Staging;
use crate::{refs, snapshot, work, workspace};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

// Only this namespace encodes an ID in the name. In particular do not
// perform text substitution on arbitrary names, log messages or file bytes.
pub(crate) fn ref_name(name: &str, ids: &BTreeMap<ObjectId, ObjectId>) -> io::Result<String> {
    let Some(suffix) = name.strip_prefix("refs/cogit/backup/") else {
        return Ok(name.to_owned());
    };
    let id: ObjectId = suffix.parse().map_err(|_| invalid("invalid backup name"))?;
    let new = ids
        .get(&id)
        .ok_or_else(|| invalid("missing backup target"))?;
    Ok(format!("refs/cogit/backup/{new}"))
}

fn clean(repo: &Repository) -> io::Result<Snapshot> {
    let files = index::read_for_update(repo)?;
    if !index::skipped(repo)?.is_empty() || snapshot::head(repo)? != files {
        return Err(invalid(
            "conversion requires a full, clean index matching HEAD",
        ));
    }
    work::check_names(repo, &files)?;
    for (path, expected) in &files {
        if work::file(repo, path)?.map(|(item, _)| item) != Some(*expected) {
            return Err(invalid(
                "modified tracked files; save or shelve before conversion",
            ));
        }
    }
    Ok(files)
}

fn destination(source: &Repository, requested: &Path) -> io::Result<PathBuf> {
    let name = requested
        .file_name()
        .ok_or_else(|| invalid("expected a new directory name"))?;
    let parent = requested
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let path = parent.canonicalize()?.join(name);
    let root = fs::metadata(source.work_tree())?;
    // A differently cased path on a folding filesystem can name the same
    // directory without having the source path as a byte prefix.
    for ancestor in path.ancestors().skip(1) {
        let meta = fs::metadata(ancestor)?;
        if (root.dev(), root.ino()) == (meta.dev(), meta.ino()) {
            return Err(invalid("conversion destination is inside the source"));
        }
    }
    if path.starts_with(source.work_tree())
        || path
            .iter()
            .any(|p| reserved_component(p.as_encoded_bytes()))
    {
        return Err(invalid(
            "destination must be outside the source and repository metadata",
        ));
    }
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(path),
        Err(e) => Err(e),
        Ok(_) => Err(invalid("conversion destination already exists")),
    }
}

fn populate(
    source: &Repository,
    target: &Repository,
    input: &Maintenance,
    mut files: Snapshot,
) -> io::Result<(usize, Maintenance)> {
    let paths = input.paths();
    if source
        .ref_names("refs")?
        .iter()
        .any(|name| name.starts_with("refs/replace/") || name.starts_with("refs/notes/"))
    {
        return Err(invalid(
            "conversion does not support notes or replacement refs",
        ));
    }
    let ids = objects::copy(source, target, &input.all_ids())?;
    refs::convert::copy(source, target, &ids, &paths)?;
    let operations = paths
        .iter()
        .filter_map(|p| p.strip_prefix("operation-").map(str::to_owned))
        .collect();
    workspace::copy_operations(source, target, &ids, &operations)?;
    for entry in files.values_mut() {
        entry.id = *ids
            .get(&entry.id)
            .ok_or_else(|| invalid("missing index object"))?;
    }
    let index = index::encode_for(target.hash_kind(), &files)?;
    File::create_new(target.git_dir().join("index"))?.write_all(&index)?;
    for (path, entry) in &files {
        work::create(target, path, *entry)?;
    }
    if clean(target)? != files {
        return Err(invalid("converted checkout differs from its index"));
    }
    // Reuse the closed-world GC proof on the actual output, including
    // unreachable objects, backup refs, both replay stacks and the shelf.
    let output = Maintenance::inspect(target)?;
    if output.all_ids() != ids.values().copied().collect() {
        return Err(invalid("converted object inventory mismatch"));
    }
    Ok((ids.len(), output))
}

fn sync_tree(root: &Path) -> io::Result<()> {
    let mut dirs = vec![root.to_owned()];
    let mut pos = 0;
    while pos < dirs.len() {
        for item in fs::read_dir(&dirs[pos])? {
            let item = item?;
            let kind = item.file_type()?;
            if kind.is_dir() {
                dirs.push(item.path());
            } else if kind.is_file() {
                File::open(item.path())?.sync_all()?;
            } else {
                return Err(invalid("unexpected entry in converted repository"));
            }
        }
        pos += 1;
    }
    for dir in dirs.iter().rev() {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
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

/// Convert only into a new sibling of a private staging directory. Never
/// recursively clean up a published path, even on a late synchronization error.
pub fn run(source: &Repository, requested: &Path, hash: HashKind) -> io::Result<Vec<u8>> {
    if source.hash_kind() == hash {
        return Err(invalid("choose a different object format"));
    }
    let dest = destination(source, requested)?;
    let parent = dest.parent().unwrap();
    let dir = File::open(parent)?;
    let input = Maintenance::inspect(source)?;
    let files = clean(source)?;
    let stage = Staging::new(parent, ".cogit-convert-")?;
    let (target, _) =
        Repository::init_with_formats(stage.path(), Some(source.ref_format()?), Some(hash))?;
    let (count, output) = populate(source, &target, &input, files.clone())?;
    sync_tree(stage.path())?;
    let held = dir.metadata()?;
    let current = fs::symlink_metadata(parent)?;
    if (held.dev(), held.ino()) != (current.dev(), current.ino()) || clean(source)? != files {
        return Err(invalid(
            "source or destination parent changed during conversion",
        ));
    }
    output.recheck(&target, &BTreeSet::new())?;
    input.recheck(source, &BTreeSet::new())?;
    stage.check()?;
    publish(&dir, stage.path(), &dest)?;
    stage.keep();
    dir.sync_all().map_err(|e| {
        io::Error::other(format!(
            "conversion published but directory sync failed; inspect the destination: {e}"
        ))
    })?;
    Ok(format!("Converted {count} objects into {}. Source unchanged; untracked files and local settings were not copied.\n",dest.display()).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        fs::rename(&original, root.path().join("moved")).unwrap();
        fs::create_dir(&original).unwrap();
        fs::write(original.join("foreign"), b"keep").unwrap();
        assert!(stage.check().is_err());
        drop(stage);
        assert_eq!(fs::read(original.join("foreign")).unwrap(), b"keep");
    }
}
