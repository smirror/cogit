//! Edit one local save without checking out an older working tree.
use super::commit_tree;
use cogit::index::Snapshot;
use cogit::object::{blob::Blob, commit::Commit, Object, ObjectId};
use cogit::repository::Repository;
use cogit::workspace::Workspace;
use cogit::{snapshot, stage};
use std::io;

struct Tip {
    id: ObjectId,
    commit: Commit,
    files: Snapshot,
}

impl Tip {
    fn read(repo: &Repository, ws: &Workspace<'_>) -> io::Result<Self> {
        let id = ws.head.local_tip()?;
        let Object::Commit(commit) = repo.objects().read(&id)? else {
            return Err(io::Error::other("branch does not point to a commit"));
        };
        if commit.parents().len() > 1 {
            return Err(io::Error::other(
                "cannot edit a merge save; inspect it with 'cogit show'",
            ));
        }
        let files = snapshot::from_tree(repo, commit.tree())?;
        if !files.is_empty() && !repo.git_dir().join("index").try_exists()? {
            return Err(io::Error::other(
                "missing index; refusing to rewrite history",
            ));
        }
        if stage::has_picks(&files, &ws.index) {
            return Err(io::Error::other(
                "existing picks; review 'cogit diff --cached' and save or unpick them first",
            ));
        }
        Ok(Self { id, commit, files })
    }
}

pub fn amend(message: Option<String>) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let ws = Workspace::begin(&repo)?;
    let old = Tip::read(&repo, &ws)?;
    let message = match message {
        None => old.commit.message().to_vec(),
        Some(mut text) => {
            if text.trim().is_empty() {
                return Err(io::Error::other(
                    "supply a non-empty message or omit it to keep the original",
                ));
            }
            commit_tree::validate_git_text(text.as_bytes())?;
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.into_bytes()
        }
    };
    if let Some(parent) = old.commit.parents().first() {
        if !matches!(repo.objects().read(parent)?, Object::Commit(_)) {
            return Err(io::Error::other("invalid parent commit"));
        }
    }
    let (files, next) = stage::prepare_save(&repo, &old.files, &ws.index, &[])?;
    let tree = if files != old.files {
        snapshot::write_tree(&repo, &files)?
    } else if message != old.commit.message() {
        old.commit.tree()
    } else {
        return Err(io::Error::other(
            "nothing to amend; edit a tracked file or supply a new message",
        ));
    };
    let replacement = Commit::new(
        tree,
        old.commit.parents().to_vec(),
        old.commit.author().clone(),
        commit_tree::committer(&repo)?,
        message,
    )?;
    let id = repo.objects().write(&Object::Commit(replacement))?;
    ws.rewrite(Some(id), next, "amend")?;
    eprintln!("Previous save: refs/cogit/backup/{}", old.id);
    Ok(format!("{id}\n").into_bytes())
}

pub fn unsave() -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let ws = Workspace::begin(&repo)?;
    let old = Tip::read(&repo, &ws)?;
    let parent = old.commit.parents().first().copied();
    let base = snapshot::from_tip(&repo, parent)?;
    // Keep the user's current tracking choices. In particular, a forgotten
    // file must not become tracked again just because the parent contains it.
    let mut next = ws.index.clone();
    let empty = Blob::new(Vec::new());
    let empty_id = empty.object_id_for(repo.hash_kind());
    for (path, entry) in &mut next {
        if let Some(previous) = base.get(path) {
            *entry = *previous;
        } else {
            // Previously saved additions become ordinary tracked new files.
            entry.id = empty_id;
            entry.intent = true;
        }
    }
    if next.values().any(|entry| entry.intent) {
        repo.objects().write_blob(&empty)?;
    }
    ws.rewrite(parent, next, "unsave")?;
    Ok(format!(
        "Undid save {}. Working files unchanged.\nBackup: refs/cogit/backup/{}\n",
        old.id, old.id
    )
    .into_bytes())
}
