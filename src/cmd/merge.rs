//! Conservative path-level merge: never guess a line merge or choose between
//! multiple independent merge bases.
use super::commit_tree;
use cogit::branch;
use cogit::index::{self, Snapshot};
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use cogit::snapshot;
use cogit::workspace::{Movement, Workspace};
use std::collections::{BTreeMap, BTreeSet};
use std::io;

type Graph = BTreeMap<ObjectId, Vec<ObjectId>>;

fn ancestors(
    repo: &Repository,
    graph: &mut Graph,
    tip: ObjectId,
) -> io::Result<BTreeSet<ObjectId>> {
    let mut result = BTreeSet::new();
    let mut visit = vec![tip];
    let store = repo.objects();
    while let Some(id) = visit.pop() {
        if !result.insert(id) {
            continue;
        }
        let parents = match graph.entry(id) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let Object::Commit(commit) = store.read(&id)? else {
                    return Err(io::Error::other("expected commit in merge history"));
                };
                entry.insert(commit.parents().to_vec())
            }
        };
        visit.extend(parents.iter().copied());
    }
    Ok(result)
}

fn merge_base(repo: &Repository, ours: ObjectId, theirs: ObjectId) -> io::Result<ObjectId> {
    let mut graph = Graph::new();
    let left = ancestors(repo, &mut graph, ours)?;
    let right = ancestors(repo, &mut graph, theirs)?;
    let mut best: BTreeSet<_> = left.intersection(&right).copied().collect();
    // Every ancestor of a common node is common too. Remove all direct parents
    // of common nodes, leaving only maximal common nodes, regardless of dates.
    for id in left.intersection(&right) {
        for parent in &graph[id] {
            best.remove(parent);
        }
    }
    match best.len() {
        1 => Ok(*best.first().unwrap()),
        0 => Err(io::Error::other("cannot merge unrelated histories")),
        _ => Err(io::Error::other(
            "multiple merge bases; refusing ambiguous merge",
        )),
    }
}

fn combine(base: &Snapshot, ours: &Snapshot, theirs: &Snapshot) -> io::Result<Snapshot> {
    let mut result = ours.clone();
    let mut conflicts = Vec::new();
    for path in base.keys().chain(theirs.keys()).collect::<BTreeSet<_>>() {
        let original = base.get(path);
        let remote = theirs.get(path);
        if remote == original {
            continue;
        }
        if ours.get(path) != original {
            conflicts.push(format!("{:?}", String::from_utf8_lossy(path)));
        } else if let Some(file) = remote {
            result.insert(path.clone(), *file);
        } else {
            result.remove(path);
        }
    }
    if !conflicts.is_empty() {
        return Err(io::Error::other(format!(
            "merge conflict (both sides changed): {}; resolve on a branch first",
            conflicts.join(", ")
        )));
    }
    index::validate(&result).map_err(|e| io::Error::other(format!("merge conflict: {e}")))?;
    Ok(result)
}

pub fn merge(name: &str) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let ws = Workspace::begin(&repo)?;
    ws.ensure_clean()?;
    let ours = ws
        .head
        .id
        .ok_or_else(|| io::Error::other("commit before merging"))?;
    let source = branch::resolve(&repo, name)?;
    let theirs = source
        .id
        .ok_or_else(|| io::Error::other("unknown branch; use branch to list local names"))?;
    let base = merge_base(&repo, ours, theirs)?;
    if base == theirs {
        return Ok(b"Already up to date\n".to_vec());
    }
    let read = |id| {
        snapshot::from_commit(&repo, id)
            .map_err(|e| io::Error::other(format!("merge conflict or unsupported tree: {e}")))
    };
    let (id, action) = if base == ours {
        read(theirs)?;
        (theirs, "Fast-forward")
    } else {
        let merged = combine(&read(base)?, &ws.index, &read(theirs)?)?;
        let tree = snapshot::write_tree(&repo, &merged)?;
        let id = commit_tree::create(
            &repo.objects(),
            tree,
            vec![ours, theirs],
            vec![format!("Merge branch '{name}'")],
        )?;
        (id, "Merged")
    };
    ws.checkout(Movement::Advance(id, &source))?;
    Ok(format!("{action} {id}\n").into_bytes())
}
