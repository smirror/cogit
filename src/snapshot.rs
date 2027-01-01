//! Translate between Git's recursive trees and the flat, stage-zero index.
use crate::index::{invalid, validate, Snapshot, Tracked};
use crate::object::store::ObjectStore;
use crate::object::tree::{Entry, Mode, Tree};
use crate::object::{Object, ObjectId};
use crate::repository::Repository;
use std::collections::{BTreeMap, BTreeSet, HashSet};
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
    from_tree(repo, commit_tree(repo, id)?)
}

fn commit_tree(repo: &Repository, id: ObjectId) -> io::Result<ObjectId> {
    match repo.objects().read(&id)? {
        Object::Commit(commit) => Ok(commit.tree()),
        _ => Err(invalid("expected commit")),
    }
}

pub fn from_tree(repo: &Repository, tree: ObjectId) -> io::Result<Snapshot> {
    expand(repo, tree, None)
}

/// Proofs are scoped to this save. Never trust an index ID in lieu of actually
/// reading its object: even an unrelated loose file may have gone missing.
#[derive(Default)]
pub(crate) struct VerifiedTree {
    dirs: BTreeMap<Vec<u8>, ObjectId>,
    blobs: HashSet<ObjectId>,
    empty: bool,
}

pub(crate) fn for_save(
    repo: &Repository,
    tip: Option<ObjectId>,
) -> io::Result<(Snapshot, VerifiedTree)> {
    let mut verified = VerifiedTree::default();
    let Some(id) = tip else {
        return Ok((Snapshot::new(), verified));
    };
    let files = expand(repo, commit_tree(repo, id)?, Some(&mut verified))?;
    Ok((files, verified))
}

fn expand(
    repo: &Repository,
    tree: ObjectId,
    mut verified: Option<&mut VerifiedTree>,
) -> io::Result<Snapshot> {
    let store = repo.objects();
    let mut result = Snapshot::new();
    let mut pending = vec![(tree, Vec::new(), 0)];
    let mut checks = Vec::new();
    // Paths often share content. One proof per ID is enough within one call.
    let mut seen = HashSet::new();
    while let Some((id, prefix, depth)) = pending.pop() {
        if depth >= MAX_DEPTH {
            return Err(invalid("tree nesting limit exceeded"));
        }
        let Object::Tree(tree) = store.read(&id)? else {
            return Err(invalid("expected tree"));
        };
        if let Some(base) = verified.as_deref_mut() {
            base.empty |= depth > 0 && tree.entries().is_empty();
            base.dirs.insert(prefix.clone(), id);
        }
        for entry in tree.entries() {
            let mut path = prefix.clone();
            path.extend(&entry.name);
            if entry.mode == Mode::Directory {
                path.push(b'/');
                pending.push((entry.id, path, depth + 1));
            } else {
                if let Some(base) = verified.as_deref_mut() {
                    if base.blobs.insert(entry.id) {
                        checks.push(entry.id);
                    }
                } else if seen.insert(entry.id) {
                    store.read_blob(&entry.id)?;
                }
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
    verify_blobs(&store, &checks)?;
    Ok(result)
}

/// Only independent, immutable object reads run concurrently. Join every
/// worker before preparing a tree; no worker can publish the index or refs.
fn verify_blobs(store: &ObjectStore, ids: &[ObjectId]) -> io::Result<()> {
    // Count distinct IDs, not paths. Two bounded readers amortize their
    // startup on medium trees without parallelizing any writes or syncs.
    const MIN_PARALLEL: usize = 512;
    const WORKERS: usize = 2;
    let check = |chunk: &[ObjectId]| -> io::Result<()> {
        for id in chunk {
            store.read_blob(id)?;
        }
        Ok(())
    };
    if ids.len() < MIN_PARALLEL {
        return check(ids);
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(WORKERS);
    if workers == 1 {
        return check(ids);
    }
    std::thread::scope(|scope| {
        let mut jobs = Vec::new();
        for chunk in ids.chunks(ids.len().div_ceil(workers)) {
            jobs.push(std::thread::Builder::new().spawn_scoped(scope, move || check(chunk))?);
        }
        for job in jobs {
            job.join()
                .map_err(|_| invalid("object verifier stopped unexpectedly"))??;
        }
        Ok(())
    })
}

impl VerifiedTree {
    /// The flat index cannot represent empty subtrees. Do not silently
    /// introduce any by substituting a saved directory for its files.
    pub(crate) fn sparse_directory(&self, prefix: &[u8]) -> io::Result<ObjectId> {
        if self.empty {
            return Err(invalid("cannot collapse a snapshot with empty subtrees"));
        }
        self.dirs
            .get(prefix)
            .copied()
            .ok_or_else(|| invalid("missing saved directory"))
    }

    pub(crate) fn write(
        mut self,
        repo: &Repository,
        files: &Snapshot,
        dirty: &BTreeSet<Vec<u8>>,
    ) -> io::Result<ObjectId> {
        // A Git tree can include an empty subtree, which the old flat writer
        // prunes. Do not accidentally preserve one below a reused directory.
        if self.empty {
            return write_tree(repo, files);
        }
        validate(files)?;
        self.directory(&repo.objects(), files, dirty, &[], 0)
    }

    fn directory(
        &mut self,
        store: &ObjectStore,
        files: &Snapshot,
        dirty: &BTreeSet<Vec<u8>>,
        prefix: &[u8],
        depth: usize,
    ) -> io::Result<ObjectId> {
        if depth >= MAX_DEPTH {
            return Err(invalid("tree nesting limit exceeded"));
        }
        if !dirty.contains(prefix) {
            if let Some(id) = self.dirs.get(prefix) {
                return Ok(*id);
            }
        }
        let mut items = Vec::new();
        let mut iter = files.range(prefix.to_vec()..);
        while let Some((path, file)) = iter.next() {
            let Some(relative) = path.strip_prefix(prefix) else {
                break;
            };
            if let Some(slash) = relative.iter().position(|b| *b == b'/') {
                let child = &path[..prefix.len() + slash + 1];
                let id = self.directory(store, files, dirty, child, depth + 1)?;
                items.push(Entry {
                    name: relative[..slash].to_vec(),
                    mode: Mode::Directory,
                    id,
                });
                // Seek past the whole byte range "child/…". Its exclusive
                // upper bound is "child0", not the next similar file name.
                let mut end = child.to_vec();
                *end.last_mut().unwrap() = b'/' + 1;
                iter = files.range(end..);
            } else {
                if file.intent {
                    return Err(invalid("unexpected intent in saved tree"));
                }
                if self.blobs.insert(file.id) {
                    store.read_blob(&file.id)?;
                }
                items.push(Entry {
                    name: relative.to_vec(),
                    mode: file.mode,
                    id: file.id,
                });
            }
        }
        store.write(&Object::Tree(Tree::new(items)?))
    }
}

pub fn write_tree(repo: &Repository, entries: &Snapshot) -> io::Result<ObjectId> {
    validate(entries)?;
    let store = repo.objects();
    let mut root = Directory::default();
    let mut seen = HashSet::new();
    for (path, tracked) in entries {
        if tracked.intent {
            continue; // Tracking a path is not a request to store an empty file.
        }
        if seen.insert(tracked.id) {
            store.read_blob(&tracked.id)?;
        }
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
