//! Read-only traversal. Validate the expected type on every edge, even if the
//! destination has already been visited via a different edge.
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use cogit::{branch, index};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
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

fn loose_ids(repo: &Repository) -> io::Result<BTreeSet<ObjectId>> {
    let mut ids = BTreeSet::new();
    for entry in fs::read_dir(repo.git_dir().join("objects"))? {
        let dir = entry?;
        let name = dir.file_name();
        let Some(prefix) = name.to_str() else {
            continue;
        };
        if prefix.len() != 2 || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if !dir.file_type()?.is_dir() {
            return Err(io::Error::other(format!(
                "invalid object directory {prefix}"
            )));
        }
        for file in fs::read_dir(dir.path())? {
            let file = file?;
            let name = file.file_name();
            if name.as_encoded_bytes().len() != 38 {
                continue;
            }
            let hex = format!("{prefix}{}", name.to_string_lossy());
            let id: ObjectId = hex
                .parse()
                .map_err(|_| io::Error::other(format!("invalid loose object path {hex:?}")))?;
            if hex != id.to_string() || !file.file_type()?.is_file() {
                return Err(io::Error::other(format!(
                    "invalid loose object path {hex:?}"
                )));
            }
            ids.insert(id);
        }
    }
    Ok(ids)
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
    let entries = index::read(&repo).map_err(|e| io::Error::other(format!("index: {e}")))?;
    todo.extend(entries.values().map(|t| (t.id, Some("blob"))));
    let mut seen = BTreeMap::new();
    walk(&repo, todo, &mut seen)?;
    let reachable = seen.len();
    let mut out = Vec::new();
    if full {
        let extra: Vec<_> = loose_ids(&repo)?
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
