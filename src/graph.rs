//! Optional history accelerators. The object store, not CGPH, defines history.
mod bloom;
mod format;
mod storage;

use crate::index::invalid;
use crate::object::commit::Commit;
use crate::object::store::ObjectStore;
use crate::object::{Object, ObjectId};
use crate::repository::Repository;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io;

struct Row {
    tree: ObjectId,
    parents: Vec<ObjectId>,
    generation: u32,
    time: u64,
    corrected: Option<u64>,
    filter: Vec<u8>,
}

/// An empty graph is the full-traversal implementation.
#[derive(Default)]
pub struct CommitGraph {
    rows: BTreeMap<ObjectId, Row>,
}

fn commit(store: &ObjectStore, id: ObjectId) -> io::Result<Commit> {
    match store.read(&id)? {
        Object::Commit(c) => Ok(c),
        _ => Err(invalid(format!("expected commit at {id}"))),
    }
}

fn timestamp(commit: &Commit) -> u64 {
    // Signature has already validated the two trailing fields.
    commit
        .committer()
        .as_str()
        .rsplit(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap()
}

/// Kahn's algorithm with edges pointing to parents. Enqueue parents in
/// recorded order only after their last child, including on unequal lanes.
pub fn topological_order<'a>(
    nodes: impl Iterator<Item = (ObjectId, &'a [ObjectId])>,
) -> io::Result<Vec<ObjectId>> {
    order(nodes, |_| false)
}

fn order<'a>(
    nodes: impl Iterator<Item = (ObjectId, &'a [ObjectId])>,
    in_base: impl Fn(&ObjectId) -> bool,
) -> io::Result<Vec<ObjectId>> {
    let mut children = HashMap::<_, usize>::new();
    let mut parents = HashMap::new();
    let mut order = Vec::<ObjectId>::new();
    for (id, links) in nodes {
        if let Some(first) = order.first() {
            first.kind().check(id)?;
        }
        order.push(id);
        if parents.insert(id, links).is_some() {
            return Err(invalid("duplicate graph node"));
        }
        for p in links {
            id.kind().check(*p)?;
            if !in_base(p) {
                *children.entry(*p).or_default() += 1;
            }
        }
    }
    order.retain(|id| !children.contains_key(id));
    let mut cursor = 0;
    while cursor < order.len() {
        let id = order[cursor];
        cursor += 1;
        let &links = parents
            .get(&id)
            .ok_or_else(|| invalid("missing graph parent"))?;
        for p in links.iter().filter(|p| !in_base(p)) {
            let count = children.get_mut(p).unwrap();
            *count -= 1;
            if *count == 0 {
                order.push(*p);
            }
        }
    }
    if order.len() != parents.len() {
        return Err(invalid("cyclic commit graph"));
    }
    Ok(order)
}

impl CommitGraph {
    fn check_objects(&self, repo: &Repository) -> io::Result<()> {
        self.check_rows(repo, self.rows.keys().copied())
    }

    fn check_rows(&self, repo: &Repository, ids: impl Iterator<Item = ObjectId>) -> io::Result<()> {
        let store = repo.objects();
        for id in ids {
            let row = &self.rows[&id];
            let actual = commit(&store, id)?;
            if actual.tree() != row.tree
                || actual.parents() != row.parents
                || timestamp(&actual) != row.time
            {
                return Err(invalid(format!("commit-graph does not match {id}")));
            }
            if !row.filter.is_empty() && row.filter != [0xff] {
                let old = row.parents.first().map(|p| self.rows[p].tree);
                let paths = bloom::changes(&store, old, row.tree)?;
                if paths.len() > bloom::MAX_PATHS
                    || paths.iter().any(|path| !bloom::maybe(&row.filter, path))
                {
                    return Err(invalid(format!("unsafe changed-path filter at {id}")));
                }
            }
        }
        Ok(())
    }

    // Walk just the new frontier. Parents in earlier layers already have
    // validated levels, trees and (where present) corrected commit dates.
    fn build_layer(&self, repo: &Repository, changed_paths: bool, dates: bool) -> io::Result<Self> {
        let store = repo.objects();
        let mut todo = VecDeque::from_iter(repo.resolve_ref("HEAD")?.id);
        for name in repo.ref_names("refs")? {
            if name.starts_with("refs/tags/") {
                let (id, object) = repo.peeled_revision(&name)?;
                if matches!(object, Object::Commit(_)) {
                    todo.push_back(id);
                }
            } else {
                todo.extend(repo.resolve_ref(&name)?.id);
            }
        }
        if todo.is_empty() {
            return Err(invalid("no reachable commits"));
        }
        let mut graph = Self::default();
        while let Some(id) = todo.pop_front() {
            if self.rows.contains_key(&id) || graph.rows.contains_key(&id) {
                continue;
            }
            let c = commit(&store, id)?;
            todo.extend(c.parents());
            graph.rows.insert(
                id,
                Row {
                    tree: c.tree(),
                    parents: c.parents().to_vec(),
                    generation: 0,
                    time: timestamp(&c),
                    corrected: None,
                    filter: Vec::new(),
                },
            );
        }
        let sorted = order(
            graph
                .rows
                .iter()
                .map(|(&id, row)| (id, row.parents.as_slice())),
            |p| self.rows.contains_key(p),
        )?;
        for id in sorted.into_iter().rev() {
            let row = &graph.rows[&id];
            let parent = |p: &ObjectId| graph.rows.get(p).unwrap_or_else(|| &self.rows[p]);
            let generation = row
                .parents
                .iter()
                .map(|p| parent(p).generation)
                .max()
                .unwrap_or(0)
                + 1;
            let corrected = dates.then(|| {
                row.parents
                    .iter()
                    .map(|p| parent(p).corrected.unwrap() + 1)
                    .fold(row.time.max(1), u64::max)
            });
            let filter = if changed_paths {
                let old = row.parents.first().map(|p| parent(p).tree);
                bloom::build(&bloom::changes(&store, old, row.tree)?)
            } else {
                Vec::new()
            };
            let row = graph.rows.get_mut(&id).unwrap();
            row.generation = generation;
            row.corrected = corrected;
            row.filter = filter;
        }
        Ok(graph)
    }

    pub fn generation(&self, id: ObjectId) -> Option<u32> {
        self.rows.get(&id).map(|row| row.generation)
    }

    /// A positive is NOT evidence of a change. Missing information also
    /// returns true. The caller must compare the actual entries.
    pub fn might_change(&self, id: ObjectId, path: &[u8]) -> bool {
        self.rows
            .get(&id)
            .is_none_or(|row| bloom::maybe(&row.filter, path))
    }

    pub fn ancestry(
        &self,
        repo: &Repository,
        ancestor: ObjectId,
        descendant: ObjectId,
    ) -> io::Result<Ancestry> {
        let hash = repo.hash_kind();
        hash.check(ancestor)?;
        hash.check(descendant)?;
        if let Some(id) = self.rows.keys().next() {
            hash.check(*id)?;
        }
        let store = repo.objects();
        let target = self.generation(ancestor);
        let mut result = Ancestry::default();
        let mut seen = HashSet::new();
        let mut pending = vec![descendant];
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let current = commit(&store, id)?;
            result.visited += 1;
            if id == ancestor {
                result.found = true;
                break;
            }
            // A strict ancestor has a strictly smaller topological level.
            // Unknown levels (including a new tip) never justify pruning.
            if self
                .generation(id)
                .zip(target)
                .is_some_and(|(level, goal)| level <= goal)
            {
                result.pruned += 1;
                continue;
            }
            pending.extend(current.parents());
        }
        if !result.found {
            // Even a negative query must name two actual commits.
            commit(&store, ancestor)?;
        }
        Ok(result)
    }
}

#[derive(Default, Debug)]
pub struct Ancestry {
    pub found: bool,
    pub visited: usize,
    pub pruned: usize,
}

/// Inclusive reachability, in the argument order of `merge-base --is-ancestor`.
pub fn is_ancestor(
    repo: &Repository,
    ancestor: ObjectId,
    descendant: ObjectId,
) -> io::Result<bool> {
    Ok(CommitGraph::read(repo)
        .unwrap_or_default()
        .ancestry(repo, ancestor, descendant)?
        .found)
}

/// Exact check on a Bloom positive, or the entire unindexed path query.
pub fn path_changed(repo: &Repository, current: &Commit, path: &[u8]) -> io::Result<bool> {
    repo.hash_kind().check(current.tree())?;
    let store = repo.objects();
    let before = match current.parents().first() {
        Some(&id) => {
            let parent = commit(&store, id)?;
            if parent.tree() == current.tree() {
                return Ok(false);
            }
            bloom::lookup(&store, parent.tree(), path)?
        }
        None => None,
    };
    Ok(before != bloom::lookup(&store, current.tree(), path)?)
}
