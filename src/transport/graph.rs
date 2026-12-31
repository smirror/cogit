//! Transfer only one branch's commit ancestry and the trees and blobs it names.
//! Pack membership alone is neither reachability nor permission to publish.
use crate::index::invalid;
use crate::object::{store::MAX_OBJECT_SIZE, tree::Mode, Object, ObjectId};
use crate::repository::Repository;
use std::collections::{BTreeMap, BTreeSet};
use std::io;

type Batch = BTreeMap<ObjectId, Vec<u8>>;
type Ids = BTreeSet<ObjectId>;

#[derive(Clone, Copy, Default)]
struct Size {
    depth: usize,
    entries: usize,
    bytes: u64,
}

struct Walk<'a> {
    repo: &'a Repository,
    // Only objects in the advertised `have` closure can fill gaps in a fetch.
    incoming: Option<(&'a Batch, &'a Ids)>,
    seen: BTreeMap<ObjectId, (&'static str, Size)>,
    remaining: u64,
}

impl Walk<'_> {
    fn load(&mut self, id: ObjectId) -> io::Result<Object> {
        let store = self.repo.objects();
        let raw = match self.incoming {
            Some((batch, have)) if !have.contains(&id) => batch
                .get(&id)
                .ok_or_else(|| invalid(format!("incomplete transfer: missing {id}")))?
                .clone(),
            _ => store.read_raw(&id)?,
        };
        self.remaining = self
            .remaining
            .checked_sub(raw.len() as u64)
            .ok_or_else(|| invalid("branch exceeds transfer limit"))?;
        if self.seen.len() >= 500_000 {
            return Err(invalid("too many objects in branch"));
        }
        let hash = self.repo.hash_kind();
        let object = Object::decode(raw, hash)?;
        if hash.digest(&object.as_bytes()) != id {
            return Err(invalid("non-canonical transfer object"));
        }
        Ok(object)
    }

    fn cached(&self, id: ObjectId, kind: &str) -> io::Result<Option<Size>> {
        match self.seen.get(&id) {
            Some((actual, size)) if *actual == kind => Ok(Some(*size)),
            Some(_) => Err(invalid("inconsistent object types in branch")),
            None => Ok(None),
        }
    }

    // Count repeated subtrees each time they occur, without expanding an
    // exponentially large checkout just to decide whether to accept it.
    fn files(&mut self, id: ObjectId, kind: &'static str, depth: usize) -> io::Result<Size> {
        if depth > crate::snapshot::MAX_DEPTH {
            return Err(invalid("tree too deep"));
        }
        if let Some(size) = self.cached(id, kind)? {
            return Ok(size);
        }
        let mut size = Size::default();
        match self.load(id)? {
            Object::Blob(blob) if kind == "blob" => size.bytes = blob.size() as u64,
            Object::Tree(tree) if kind == "tree" => {
                for entry in tree.entries() {
                    let child = self.files(entry.id, entry.mode.kind(), depth + 1)?;
                    size.entries += 1 + child.entries;
                    size.bytes += child.bytes;
                    size.depth = size.depth.max(1 + child.depth);
                    if size.depth > crate::snapshot::MAX_DEPTH
                        || size.entries > 500_000
                        || size.bytes > MAX_OBJECT_SIZE
                        || entry.name.len() > 255
                    {
                        return Err(invalid("expanded checkout exceeds transfer limits"));
                    }
                }
            }
            _ => return Err(invalid("wrong object type in transferred tree")),
        }
        self.seen.insert(id, (kind, size));
        Ok(size)
    }
}

fn history(repo: &Repository, tip: ObjectId, incoming: Option<(&Batch, &Ids)>) -> io::Result<Ids> {
    let mut graph = Walk {
        repo,
        incoming,
        seen: BTreeMap::new(),
        remaining: MAX_OBJECT_SIZE,
    };
    let mut pending = vec![tip];
    while let Some(id) = pending.pop() {
        if graph.cached(id, "commit")?.is_some() {
            continue;
        }
        let Object::Commit(commit) = graph.load(id)? else {
            return Err(invalid("branch does not name a commit"));
        };
        graph.seen.insert(id, ("commit", Size::default()));
        graph.files(commit.tree(), Mode::Directory.kind(), 0)?;
        pending.extend_from_slice(commit.parents());
    }
    Ok(graph.seen.into_keys().collect())
}

pub(super) fn outgoing(repo: &Repository, tip: ObjectId, old: Option<ObjectId>) -> io::Result<Ids> {
    let mut ids = history(repo, tip, None)?;
    if let Some(base) = old {
        if !ids.contains(&base) {
            return Err(invalid(
                "non-fast-forward push; fetch and integrate the remote branch first",
            ));
        }
        let known = history(repo, base, None)?;
        ids.retain(|id| !known.contains(id));
    }
    Ok(ids)
}

pub(super) fn local(repo: &Repository, old: Option<ObjectId>) -> io::Result<Ids> {
    match old {
        Some(id) => history(repo, id, None),
        None => Ok(Ids::new()),
    }
}

pub(super) fn install(
    repo: &Repository,
    tip: ObjectId,
    old: Option<ObjectId>,
    have: &Ids,
    batch: Batch,
) -> io::Result<()> {
    let ids = history(repo, tip, Some((&batch, have)))?;
    if old.is_some_and(|id| !ids.contains(&id)) {
        return Err(invalid("non-fast-forward fetch: tracking branch unchanged"));
    }
    let store = repo.objects();
    for (id, raw) in batch {
        if ids.contains(&id) && !have.contains(&id) {
            // The full graph was checked above. Nothing moves a ref until all
            // its objects are installed and readable from the live store.
            if store.write(&Object::decode(raw, repo.hash_kind())?)? != id {
                return Err(invalid("transfer object changed"));
            }
        }
    }
    if history(repo, tip, None)? != ids {
        return Err(invalid("branch changed during fetch"));
    }
    Ok(())
}
