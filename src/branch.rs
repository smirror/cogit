use crate::index::invalid;
use crate::refs::ResolvedRef;
use crate::repository::Repository;
use crate::workspace::{guard, Movement, Workspace};
use std::fs;
use std::io;

const HEADS: &str = "refs/heads/";

pub fn resolve(repo: &Repository, name: &str) -> io::Result<ResolvedRef> {
    if name.is_empty()
        || name == "HEAD"
        || name.starts_with('-')
        || name.starts_with("refs/")
        || name.parse::<crate::object::ObjectId>().is_ok()
    {
        return Err(invalid("use a short, unambiguous local branch name"));
    }
    let full = format!("{HEADS}{name}");
    let tip = repo.resolve_ref(&full)?;
    if tip.target() != full {
        return Err(invalid("symbolic branch aliases are not supported"));
    }
    Ok(tip)
}

pub fn create(repo: &Repository, name: &str) -> io::Result<()> {
    let _guard = guard(repo, false)?;
    let head = repo
        .resolve_ref("HEAD")?
        .id
        .ok_or_else(|| invalid("create the first commit before branching"))?;
    let branch = resolve(repo, name)?;
    if branch.id.is_some() {
        return Err(invalid("branch already exists; use switch to select it"));
    }
    repo.update_resolved(&branch, head)
}

pub fn loose_refs(repo: &Repository, namespace: &str) -> io::Result<Vec<String>> {
    if !matches!(namespace, "refs" | "refs/heads" | "refs/tags") {
        return Err(invalid("unknown ref namespace"));
    }
    match fs::symlink_metadata(repo.git_dir().join("packed-refs")) {
        Ok(_) => return Err(invalid("cannot list loose refs: packed-refs unsupported")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let mut pending = vec![String::from(namespace)];
    let mut names = Vec::new();
    while let Some(dir) = pending.pop() {
        let path = repo.git_dir().join(&dir);
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Err(invalid("invalid branch directory"));
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| invalid("non-UTF8 branch name"))?;
            if name.ends_with(".lock") {
                continue;
            }
            let full = format!("{dir}/{name}");
            if entry.file_type()?.is_dir() {
                pending.push(full);
            } else {
                repo.resolve_ref(&full)?;
                names.push(full);
            }
        }
    }
    names.sort();
    Ok(names)
}

pub fn list(repo: &Repository) -> io::Result<String> {
    let head = repo.resolve_ref("HEAD")?;
    let mut out = String::new();
    for name in loose_refs(repo, "refs/heads")? {
        out.push_str(if name == head.target() { "* " } else { "  " });
        out.push_str(&name[HEADS.len()..]);
        out.push('\n');
    }
    Ok(out)
}

pub enum SwitchResult {
    Current,
    Created,
    Switched,
}

pub fn switch(repo: &Repository, name: &str) -> io::Result<SwitchResult> {
    let ws = Workspace::begin(repo)?;
    let branch = resolve(repo, name)?;
    if branch.target() == ws.head.target() {
        return Ok(SwitchResult::Current);
    }
    if branch.id.is_none() {
        let id = ws
            .head
            .id
            .ok_or_else(|| invalid("make your first save before creating a branch"))?;
        ws.ensure_clean()?;
        // The new branch has the same tree, so no files or index need updating.
        crate::refs::LockedHead::create_and_switch(repo, &ws.head, &branch, id)?;
        return Ok(SwitchResult::Created);
    }
    ws.checkout(Movement::Switch(&branch))?;
    Ok(SwitchResult::Switched)
}
