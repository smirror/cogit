//! Optional history accelerators. The object store, not CGPH, defines history.
mod bloom;
mod format;

use crate::index::invalid;
use crate::object::commit::Commit;
use crate::object::store::ObjectStore;
use crate::object::{Object, ObjectId};
use crate::repository::Repository;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::PathBuf;

struct Row {
    tree: ObjectId,
    parents: Vec<ObjectId>,
    generation: u32,
    time: u64,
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
    let mut children = HashMap::<_, usize>::new();
    let mut parents = HashMap::new();
    let mut order = Vec::new();
    for (id, links) in nodes {
        order.push(id);
        if parents.insert(id, links).is_some() {
            return Err(invalid("duplicate graph node"));
        }
        for p in links {
            *children.entry(*p).or_default() += 1;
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
        for p in links {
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

fn graph_path(repo: &Repository) -> io::Result<PathBuf> {
    let info = repo.git_dir().join("objects/info");
    if !fs::symlink_metadata(&info)?.is_dir() {
        return Err(invalid("expected objects/info directory"));
    }
    Ok(info.join("commit-graph"))
}

fn read_file(path: PathBuf, limit: usize) -> io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(invalid("invalid commit-graph file"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

// A Git checksum protects against byte damage but does not attest that the
// filters were computed from these trees. Remember just the 20-byte checksum
// of our own build, separately from Git's file. Foreign graphs (even correctly
// re-checksummed edits) must pass an object-based check before pruning.
const RECEIPT: &str = "commit-graph.checksum";

impl CommitGraph {
    pub fn read(repo: &Repository) -> io::Result<Self> {
        let bytes = read_file(graph_path(repo)?, format::LIMIT)?;
        let graph = format::decode(&bytes)?;
        if read_file(repo.git_dir().join(RECEIPT), 20).ok().as_deref()
            != Some(&bytes[bytes.len() - 20..])
        {
            graph.check_objects(repo)?;
        }
        Ok(graph)
    }

    /// Unlike a query, verify even a locally generated file against objects.
    pub fn verify(repo: &Repository) -> io::Result<usize> {
        let graph = format::decode(&read_file(graph_path(repo)?, format::LIMIT)?)?;
        graph.check_objects(repo)?;
        Ok(graph.rows.len())
    }

    fn check_objects(&self, repo: &Repository) -> io::Result<()> {
        let store = repo.objects();
        for (&id, row) in &self.rows {
            let actual = commit(&store, id)?;
            if actual.tree() != row.tree
                || actual.parents() != row.parents
                || timestamp(&actual) != row.time
            {
                return Err(invalid(format!("commit-graph does not match {id}")));
            }
            if !row.filter.is_empty() && row.filter != [0xff] {
                let paths = self.changes(&store, row)?;
                if paths.len() > bloom::MAX_PATHS
                    || paths.iter().any(|path| !bloom::maybe(&row.filter, path))
                {
                    return Err(invalid(format!("unsafe changed-path filter at {id}")));
                }
            }
        }
        Ok(())
    }

    fn changes(&self, store: &ObjectStore, row: &Row) -> io::Result<Vec<Vec<u8>>> {
        let old = row.parents.first().map(|p| self.rows[p].tree);
        bloom::changes(store, old, row.tree)
    }

    /// Rebuild from HEAD and all refs, not from the previous graph.
    pub fn write(repo: &Repository, changed_paths: bool) -> io::Result<usize> {
        let path = graph_path(repo)?;
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => (),
            Ok(_) => return Err(invalid("expected regular commit-graph file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        if path.with_file_name("commit-graphs").try_exists()? {
            return Err(invalid("split commit-graphs unsupported"));
        }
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
        let mut graph = Self::default();
        while let Some(id) = todo.pop_front() {
            if graph.rows.contains_key(&id) {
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
                    filter: Vec::new(),
                },
            );
        }
        if graph.rows.is_empty() {
            return Err(invalid("no reachable commits"));
        }
        let sorted = topological_order(
            graph
                .rows
                .iter()
                .map(|(&id, row)| (id, row.parents.as_slice())),
        )?;
        for id in sorted.into_iter().rev() {
            let row = &graph.rows[&id];
            let generation = row
                .parents
                .iter()
                .map(|p| graph.rows[p].generation)
                .max()
                .unwrap_or(0)
                + 1;
            let filter = if changed_paths {
                bloom::build(&graph.changes(&store, row)?)
            } else {
                Vec::new()
            };
            let row = graph.rows.get_mut(&id).unwrap();
            row.generation = generation;
            row.filter = filter;
        }
        let bytes = format::encode(&graph, changed_paths)?;
        let lock = path.with_extension("lock");
        let mut file = File::create_new(&lock)?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&lock, &path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&lock);
        }
        result?;
        // Loss of this optimization is harmless, including after a crash.
        if let Ok(mut receipt) = tempfile::NamedTempFile::new_in(repo.git_dir()) {
            if receipt.write_all(&bytes[bytes.len() - 20..]).is_ok() {
                let _ = receipt.persist(repo.git_dir().join(RECEIPT));
            }
        }
        Ok(graph.rows.len())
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
