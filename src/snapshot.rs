//! Translate between Git's recursive trees and the flat, stage-zero index.
use crate::index::{invalid, validate, Snapshot, Tracked};
use crate::object::store::ObjectStore;
use crate::object::tree::{Entry, Mode, Tree};
use crate::object::{Object, ObjectId};
use crate::repository::Repository;
use std::collections::BTreeMap;
use std::io;

pub const MAX_DEPTH: usize = 128;

pub fn head(repo: &Repository) -> io::Result<Snapshot> {
    from_tip(repo, repo.resolve_ref("HEAD")?.id)
}

/// Use the same tip the caller displays or locks, including an unborn branch.
pub fn from_tip(repo: &Repository, tip: Option<ObjectId>) -> io::Result<Snapshot> {
    match tip {
        Some(id) => from_commit(repo, id),
        None => Ok(Snapshot::new()),
    }
}

pub fn from_commit(repo: &Repository, id: ObjectId) -> io::Result<Snapshot> {
    let store = repo.objects();
    let Object::Commit(commit) = store.read(&id)? else {
        return Err(invalid("expected commit"));
    };
    from_tree(repo, commit.tree())
}

pub fn from_tree(repo: &Repository, tree: ObjectId) -> io::Result<Snapshot> {
    let store = repo.objects();
    let mut result = Snapshot::new();
    let mut pending = vec![(tree, Vec::new(), 0)];
    while let Some((id, prefix, depth)) = pending.pop() {
        if depth >= MAX_DEPTH {
            return Err(invalid("tree nesting limit exceeded"));
        }
        let Object::Tree(tree) = store.read(&id)? else {
            return Err(invalid("expected tree"));
        };
        for entry in tree.entries() {
            let mut path = prefix.clone();
            path.extend(&entry.name);
            if entry.mode == Mode::Directory {
                path.push(b'/');
                pending.push((entry.id, path, depth + 1));
            } else {
                store.read_blob(&entry.id)?;
                result.insert(
                    path,
                    Tracked {
                        mode: entry.mode,
                        id: entry.id,
                        intent: false,
                    },
                );
            }
        }
    }
    validate(&result)?;
    Ok(result)
}

pub fn write_tree(repo: &Repository, entries: &Snapshot) -> io::Result<ObjectId> {
    validate(entries)?;
    let store = repo.objects();
    let mut root = Directory::default();
    for (path, tracked) in entries {
        if tracked.intent {
            continue; // Tracking a path is not a request to store an empty file.
        }
        store.read_blob(&tracked.id)?;
        let mut parts = path.split(|&c| c == b'/');
        let name = parts.next_back().unwrap();
        let mut dir = &mut root;
        for (depth, part) in parts.enumerate() {
            if depth + 1 >= MAX_DEPTH {
                return Err(invalid("tree nesting limit exceeded"));
            }
            dir = dir.children.entry(part).or_default();
        }
        dir.files.push(Entry {
            name: name.to_vec(),
            id: tracked.id,
            mode: tracked.mode,
        });
    }
    root.store(&store)
}

#[derive(Default)]
struct Directory<'a> {
    children: BTreeMap<&'a [u8], Directory<'a>>,
    files: Vec<Entry>,
}

impl Directory<'_> {
    fn store(mut self, store: &ObjectStore) -> io::Result<ObjectId> {
        for (name, child) in self.children {
            self.files.push(Entry {
                mode: Mode::Directory,
                name: name.to_vec(),
                id: child.store(store)?,
            });
        }
        store.write(&Object::Tree(Tree::new(self.files)?))
    }
}
