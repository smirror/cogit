use crate::index::invalid;
use crate::object::{Object, ObjectId};
use crate::refs::ResolvedRef;
use crate::repository::Repository;
use crate::workspace::{Movement, Workspace};
use std::collections::HashSet;
use std::fs;
use std::io;

const HEADS: &str = "refs/heads/";

pub fn resolve(repo: &Repository, name: &str) -> io::Result<ResolvedRef> {
    named_ref(repo, HEADS, name)
}

const TAGS: &str = "refs/tags/";
fn named_ref(repo: &Repository, prefix: &str, name: &str) -> io::Result<ResolvedRef> {
    if name.is_empty()
        || name == "HEAD"
        || name.starts_with('-')
        || name.starts_with("refs/")
        || name.parse::<crate::object::ObjectId>().is_ok()
    {
        return Err(invalid("use a short, unambiguous branch or tag name"));
    }
    let full = format!("{prefix}{name}");
    let tip = repo.resolve_ref(&full)?;
    if tip.target() != full {
        return Err(invalid("symbolic branch or tag aliases are not supported"));
    }
    Ok(tip)
}

pub fn create(repo: &Repository, name: &str) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    let head = ws
        .head
        .id
        .ok_or_else(|| invalid("create the first commit before branching"))?;
    let branch = resolve(repo, name)?;
    if branch.id.is_some() {
        return Err(invalid("branch already exists; use switch to select it"));
    }
    if named_ref(repo, TAGS, name)?.id.is_some() {
        return Err(invalid("name is already a tag"));
    }
    let mut before = ws.head.values();
    before.extend(branch.values());
    let mut after = before.clone();
    after.insert(branch.target().into(), Some(head.to_string()));
    ws.change_refs("branch", before, after)
}

fn merged(repo: &Repository, from: ObjectId, ancestor: ObjectId) -> io::Result<bool> {
    let mut todo = vec![from];
    let mut seen = HashSet::new();
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Object::Commit(commit) = repo.objects().read(&id)? else {
            return Err(invalid("expected commit while checking ancestry"));
        };
        if id == ancestor {
            return Ok(true);
        }
        todo.extend(commit.parents());
    }
    Ok(false)
}

pub fn edit(repo: &Repository, name: &str, rename: Option<&str>) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    let head = &ws.head;
    let old = resolve(repo, name)?;
    let id = old.id.ok_or_else(|| invalid("unknown branch"))?;
    if !loose_refs(repo, "refs/heads")?
        .iter()
        .any(|n| n == old.target())
    {
        return Err(invalid("use the exact branch name"));
    }
    let mut before = head.values();
    before.extend(old.values());
    let mut after = before.clone();
    if let Some(new) = rename {
        let dst = resolve(repo, new)?;
        if dst.id.is_some()
            || dst.target() == head.target()
            || named_ref(repo, TAGS, new)?.id.is_some()
        {
            return Err(invalid("destination name is already in use"));
        }
        before.extend(dst.values());
        after.insert(dst.target().into(), Some(id.to_string()));
        if head.target() == old.target() {
            head.local_tip()?;
            after.insert("HEAD".into(), Some(format!("ref: {}", dst.target())));
        }
    } else {
        if head.target() == old.target() {
            return Err(invalid(
                "switch away from the current branch before deleting it",
            ));
        }
        if !merged(
            repo,
            head.id.ok_or_else(|| invalid("no commit at HEAD"))?,
            id,
        )? {
            return Err(invalid(
                "branch is not merged into HEAD; merge it before deleting",
            ));
        }
    }
    after.insert(old.target().into(), None);
    ws.change_refs(
        if rename.is_some() {
            "branch rename"
        } else {
            "branch delete"
        },
        before,
        after,
    )
}

pub fn tag(repo: &Repository, name: &str, revision: Option<&str>, delete: bool) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    let head = &ws.head;
    let tag = named_ref(repo, TAGS, name)?;
    let mut before = head.values();
    before.extend(tag.values());
    let mut after = before.clone();
    let value = if delete {
        let id = tag.id.ok_or_else(|| invalid("expected an existing tag"))?;
        if tag.target() == head.target()
            || !loose_refs(repo, "refs/tags")?
                .iter()
                .any(|n| n == tag.target())
        {
            return Err(invalid("expected an existing tag not used by HEAD"));
        }
        // Replay publishes commit IDs only. Do not remove a native Git tag
        // that we could not put back, even when its ref is well formed.
        if !matches!(repo.objects().read(&id)?, Object::Commit(_)) {
            return Err(invalid("only lightweight tags pointing to commits can be deleted; inspect this tag with Git"));
        }
        None
    } else {
        let branch = resolve(repo, name)?;
        if tag.id.is_some() || branch.id.is_some() || head.target() == branch.target() {
            return Err(invalid("name already exists; choose a new tag name"));
        }
        let (id, obj) = repo.revision(revision.unwrap_or("HEAD"))?;
        if !matches!(obj, Object::Commit(_)) {
            return Err(invalid("tag requires a commit"));
        }
        Some(id.to_string())
    };
    after.insert(tag.target().into(), value);
    ws.change_refs(if delete { "tag delete" } else { "tag" }, before, after)
}

pub fn tags(repo: &Repository) -> io::Result<String> {
    Ok(loose_refs(repo, "refs/tags")?
        .into_iter()
        .map(|name| format!("{}\n", &name[TAGS.len()..]))
        .collect())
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
        if named_ref(repo, TAGS, name)?.id.is_some() {
            return Err(invalid("name is already a tag; switch expects a branch"));
        }
        let id = ws
            .head
            .id
            .ok_or_else(|| invalid("make your first save before creating a branch"))?;
        ws.ensure_clean()?;
        // The new branch has the same tree, so no files or index need updating.
        let mut before = ws.head.values();
        if before.contains_key(branch.target()) {
            return Err(invalid("cannot switch to an alias of HEAD"));
        }
        before.extend(branch.values());
        let mut after = before.clone();
        after.insert(branch.target().into(), Some(id.to_string()));
        after.insert("HEAD".into(), Some(format!("ref: {}", branch.target())));
        ws.change_refs("switch", before, after)?;
        return Ok(SwitchResult::Created);
    }
    ws.checkout(Movement::Switch(&branch))?;
    Ok(SwitchResult::Switched)
}
