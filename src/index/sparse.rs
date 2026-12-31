//! Directory selection via skip-worktree, optionally with collapsed trees.
//! The entire index and every saved blob survive. A sparse transition is a
//! change of representation, not a commit or a new undo cursor position.
use super::*;
use crate::{refs::LockedHead, snapshot, work, workspace};
use serde::{Deserialize, Serialize};

pub(crate) const JOURNAL: &str = "sparse-transition";

#[derive(Serialize, Deserialize)]
struct Plan {
    before: String,
    after: String,
    hidden: Vec<Vec<u8>>,
}

impl Plan {
    fn persist(&self, repo: &Repository) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(repo.git_dir())?;
        let data = serde_json::to_vec(self)?;
        file.write_all(&data)?;
        file.write_all(repo.hash_kind().digest(&data).as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(repo.git_dir().join(JOURNAL))?;
        Ok(())
    }
}

/// Set literal directory prefixes; None restores a fully populated worktree.
pub fn set(repo: &Repository, directories: Option<&[PathBuf]>) -> io::Result<()> {
    set_with_index(repo, directories, None)
}

/// Absent a layout flag, retain the current format until checkout is disabled.
pub fn set_with_index(
    repo: &Repository,
    directories: Option<&[PathBuf]>,
    sparse_index: Option<bool>,
) -> io::Result<()> {
    let _guard = workspace::guard(repo, false)?;
    let lock = IndexLock::acquire(repo)?;
    let head = repo.resolve_ref("HEAD")?;
    let _refs = LockedHead::acquire(repo, &head, None)?;
    let mut state = Loaded::load_for_write(repo)?;
    check_present(repo, &state)?;
    let collapse = directories.is_some() && sparse_index.unwrap_or(state.directories.is_some());
    if collapse && state.base.is_some() {
        return Err(invalid(directories::SPLIT_ERROR));
    }
    let (files, tree) = snapshot::for_save(repo, head.id)?;
    if !state.matches(&files) {
        return Err(invalid(
            "save or unpick pending index changes before sparse checkout",
        ));
    }
    let Some(sum) = state.checksum else {
        return Err(invalid("sparse checkout needs a saved index"));
    };
    let mut prefixes = Vec::new();
    if let Some(dirs) = directories {
        if dirs.is_empty() {
            return Err(invalid("specify at least one tracked directory"));
        }
        for dir in dirs {
            let mut p = work::relative(repo, dir)?;
            if !p.is_empty() {
                p.push(b'/');
            }
            if !files
                .range(p.clone()..)
                .next()
                .is_some_and(|(path, _)| path.starts_with(&p))
            {
                return Err(invalid(format!("not a saved directory: {dir:?}")));
            }
            prefixes.push(p);
        }
    }
    work::check_names(repo, &files)?;
    let mut hidden = Vec::new();
    let mut exposed = Vec::new();
    for record in &mut state.records {
        let path = &record.path;
        let skip = directories.is_some() && !prefixes.iter().any(|p| path.starts_with(p));
        if skip == record.skip {
            continue;
        }
        let expected = if record.skip { None } else { Some(record.file) };
        if work::file(repo, path)?.map(|x| x.0) != expected {
            return Err(invalid(format!(
                "modified or untracked sparse path {:?}; move it aside first",
                String::from_utf8_lossy(path)
            )));
        }
        if skip {
            hidden.push(path.clone());
        } else {
            exposed.push(path.clone());
        }
        *record = Record {
            skip,
            ..Record::new(path, record.file, 0)
        };
    }
    let dirs = collapse
        .then(|| directories::collapse(&state.records, &tree))
        .transpose()?;
    let layout_changed = state.directories != dirs;
    if layout_changed {
        if state.unknown_extension {
            return Err(invalid("refusing to discard an unknown index extension"));
        }
        state.directories = dirs;
        state.tree = None; // TREE counts physical entries, not expanded files.
    }
    if hidden.is_empty() && exposed.is_empty() {
        if layout_changed {
            lock.commit(Some(sum), &state.serialise(repo)?)?;
        }
        return Ok(());
    }
    let bytes = state.serialise(repo)?;
    let plan = Plan {
        before: sum.to_string(),
        after: hex::encode(&bytes[bytes.len() - repo.hash_kind().len()..]),
        hidden,
    };
    plan.persist(repo)?;
    // No overwriting: create checks absence atomically; remove rechecks bytes
    // and mode. Leave the journal for `recover` after any partial failure.
    for path in &exposed {
        work::create(repo, path, files[path])?;
    }
    for path in &plan.hidden {
        work::remove(repo, path, files[path])?;
    }
    lock.commit(Some(sum), &bytes)?;
    fs::remove_file(repo.git_dir().join(JOURNAL))
}

/// Called under the workspace guard. Only restore missing original paths.
/// Never delete a new file on rollback, even if its bytes match a blob.
pub(crate) fn recover(repo: &Repository) -> io::Result<Option<&'static str>> {
    let path = repo.git_dir().join(JOURNAL);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() => return Err(invalid("unsafe sparse journal")),
        _ => (),
    }
    if repo.git_dir().join("worktree-recovery").try_exists()? {
        return Err(invalid("overlapping recovery journals; preserve both"));
    }
    let _lock = IndexLock::acquire(repo)?;
    let data = fs::read(&path)?;
    let hash = repo.hash_kind();
    let (payload, sum) = data.split_at(data.len().saturating_sub(hash.len()));
    if hash.digest(payload).as_bytes() != sum {
        return Err(invalid("sparse journal checksum mismatch"));
    }
    let plan: Plan = serde_json::from_slice(payload)?;
    hash.parse(&plan.before)?;
    hash.parse(&plan.after)?;
    let state = Loaded::load(repo)?;
    let actual = state
        .checksum
        .ok_or_else(|| invalid("missing sparse index"))?
        .to_string();
    let result = if actual == plan.before {
        let mut restore = Vec::new();
        for name in &plan.hidden {
            let i = state
                .records
                .binary_search_by(|r| r.path.cmp(name))
                .map_err(|_| invalid("unknown sparse recovery path"))?;
            let record = &state.records[i];
            if record.stage != 0 || record.skip || record.file.intent {
                return Err(invalid("unexpected sparse preimage"));
            }
            repo.objects().read_blob(&record.file.id)?;
            match work::file(repo, name)? {
                None => restore.push(record),
                Some((entry, _)) if entry == record.file => (),
                _ => {
                    return Err(invalid(
                        "modified sparse recovery path; move it aside first",
                    ))
                }
            }
        }
        for r in restore {
            work::create(repo, &r.path, r.file)?;
        }
        "restored original sparse paths; any newly materialized files were kept"
    } else if actual == plan.after {
        "finished sparse checkout"
    } else {
        return Err(invalid(
            "index changed during sparse checkout; preserve the journal",
        ));
    };
    fs::remove_file(path)?;
    Ok(Some(result))
}
