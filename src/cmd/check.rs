//! Read-only traversal. Validate the expected type on every edge, even if the
//! destination has already been visited via a different edge.
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use cogit::{branch, index};
use std::collections::BTreeMap;
use std::io::{self, Write};

type Edge = (ObjectId, Option<&'static str>);

fn walk(
    repo: &Repository,
    mut todo: Vec<Edge>,
    seen: &mut BTreeMap<ObjectId, &'static str>,
) -> io::Result<()> {
    let store = repo.objects();
    while let Some((id, expected)) = todo.pop() {
        let kind = if let Some(&kind) = seen.get(&id) {
            kind
        } else {
            let obj = store.read(&id).map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => io::Error::other(format!("missing object {id}")),
                io::ErrorKind::Unsupported => e,
                _ => io::Error::other(format!("corrupt or unreadable object {id}: {e}")),
            })?;
            match &obj {
                Object::Blob(_) => (),
                Object::Tag(tag) => todo.push((tag.target(), Some(tag.target_kind()))),
                Object::Commit(commit) => {
                    todo.push((commit.tree(), Some("tree")));
                    todo.extend(commit.parents().iter().map(|&p| (p, Some("commit"))));
                }
                Object::Tree(tree) => {
                    todo.extend(tree.entries().iter().map(|e| (e.id, Some(e.mode.kind()))))
                }
            }
            seen.insert(id, obj.kind());
            obj.kind()
        };
        if let Some(want) = expected {
            if kind != want {
                return Err(io::Error::other(format!(
                    "corrupt link to {id}: expected {want}, found {kind}"
                )));
            }
        }
    }
    Ok(())
}

pub fn check(full: bool) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let mut todo = Vec::new();
    let head = repo
        .resolve_ref("HEAD")
        .map_err(|e| io::Error::other(format!("HEAD: {e}")))?;
    if let Some(id) = head.id {
        todo.push((id, Some("commit")));
    } else if !head.target().starts_with("refs/heads/") {
        return Err(io::Error::other("HEAD: invalid unborn branch"));
    }
    for name in branch::loose_refs(&repo, "refs")? {
        let id = repo
            .resolve_ref(&name)?
            .id
            .ok_or_else(|| io::Error::other(format!("missing ref target: {name}")))?;
        todo.push((id, name.starts_with("refs/heads/").then_some("commit")));
    }
    let entries = index::read_stages(&repo).map_err(|e| io::Error::other(format!("index: {e}")))?;
    todo.extend(entries.values().map(|t| (t.id, Some("blob"))));
    let mut seen = BTreeMap::new();
    walk(&repo, todo, &mut seen)?;
    let reachable = seen.len();
    let mut out = Vec::new();
    if full {
        let mut ids = cogit::pack::loose_ids(&repo)?;
        ids.extend(cogit::pack::packed_ids(&repo)?);
        let extra: Vec<_> = ids
            .into_iter()
            .filter(|id| !seen.contains_key(id))
            .collect();
        walk(
            &repo,
            extra.iter().map(|&id| (id, None)).collect(),
            &mut seen,
        )?;
        for id in extra {
            writeln!(out, "unreferenced {} {id}", seen[&id])?;
        }
    }
    writeln!(
        out,
        "OK: {} objects checked, {reachable} reachable, {} index entries",
        seen.len(),
        entries.len()
    )?;
    Ok(out)
}
