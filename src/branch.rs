use crate::index::invalid;
use crate::object::{commit::Signature, tag::Tag, Object, ObjectId};
use crate::refs::ResolvedRef;
use crate::repository::Repository;
use crate::workspace::{Movement, Workspace};
use std::collections::HashSet;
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

// Fail a conflicting loose spelling before recording an immutable operation.
// Transactions check again under the locks (also for undo and redo).
fn check_creation(repo: &Repository, tip: &ResolvedRef) -> io::Result<()> {
    if !repo.reftable()? {
        repo.check_ref_slot(tip.target())?;
    }
    Ok(())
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
    check_creation(repo, &branch)?;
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
        check_creation(repo, &dst)?;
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
    change_tag(repo, name, revision, delete, None)
}

pub fn annotate(
    repo: &Repository,
    name: &str,
    revision: Option<&str>,
    tagger: Signature,
    message: String,
) -> io::Result<()> {
    change_tag(repo, name, revision, false, Some((tagger, message)))
}

fn change_tag(
    repo: &Repository,
    name: &str,
    revision: Option<&str>,
    delete: bool,
    annotation: Option<(Signature, String)>,
) -> io::Result<()> {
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
        // Never create a journal step that replay cannot restore. This also
        // checks the declared type on every edge of a native nested tag.
        repo.check_tip(tag.target(), id)?;
        None
    } else {
        let branch = resolve(repo, name)?;
        if tag.id.is_some() || branch.id.is_some() || head.target() == branch.target() {
            return Err(invalid("name already exists; choose a new tag name"));
        }
        check_creation(repo, &tag)?;
        let (id, obj) = repo.revision(revision.unwrap_or("HEAD"))?;
        let kind = obj.kind();
        if !matches!(repo.peel(id, obj)?.1, Object::Commit(_)) {
            return Err(invalid("tag requires a commit"));
        }
        let id = if let Some((tagger, message)) = annotation {
            let message = message.trim_end_matches('\n');
            if message.trim().is_empty() {
                return Err(invalid("supply a non-empty tag message"));
            }
            let tag = Tag::new(id, kind, name, tagger, format!("{message}\n").into_bytes())?;
            repo.objects().write(&Object::Tag(tag))?
        } else {
            id
        };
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

/// Compatibility entry point for check and GC. Includes packed-only names.
pub fn loose_refs(repo: &Repository, namespace: &str) -> io::Result<Vec<String>> {
    repo.ref_names(namespace)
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
        check_creation(repo, &branch)?;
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
