//! One-way publication of a verified copy. Never mutate the source's format
//! declaration: old and new object namespaces cannot share an index or cursor.
mod objects;

use crate::gc::Maintenance;
use crate::index::{self, invalid, Snapshot};
use crate::object::{HashKind, ObjectId};
use crate::repository::Repository;
use crate::staging_dir::Destination;
use crate::{refs, snapshot, work, workspace};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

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
    let mut native = BTreeMap::new();
    for name in ["ORIG_HEAD", "FETCH_HEAD"] {
        if paths.contains(name) {
            native.insert(name, File::create_new(target.git_dir().join(name))?);
        }
    }
    input.native_roots(source, |name, id, suffix| {
        let file = native
            .get_mut(name)
            .ok_or_else(|| invalid("missing native root"))?;
        let mapped = ids
            .get(&id)
            .ok_or_else(|| invalid("unmapped native root"))?;
        write!(file, "{mapped}")?;
        file.write_all(suffix)
    })?;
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

/// Convert only into a new sibling of a private staging directory. Never
/// recursively clean up a published path, even on a late synchronization error.
pub fn run(source: &Repository, requested: &Path, hash: HashKind) -> io::Result<Vec<u8>> {
    if source.hash_kind() == hash {
        return Err(invalid("choose a different object format"));
    }
    let dest = Destination::new(source.work_tree(), requested, "conversion")?;
    let input = Maintenance::inspect(source)?;
    let files = clean(source)?;
    let stage = dest.stage(".cogit-convert-")?;
    let (target, _) =
        Repository::init_with_formats(stage.path(), Some(source.ref_format()?), Some(hash))?;
    let (count, output) = populate(source, &target, &input, files.clone())?;
    dest.publish(stage, || {
        if clean(source)? != files {
            return Err(invalid(
                "source or destination parent changed during conversion",
            ));
        }
        output.recheck(&target, &BTreeSet::new())?;
        input.recheck(source, &BTreeSet::new())
    })?;
    Ok(format!("Converted {count} objects into {}. Source unchanged; untracked files, hooks, local settings, description and commit message scratch files were not copied.\n",dest.path().display()).into_bytes())
}
