//! Keep the conservative path-level merge as a baseline for the line lab.
mod lines;
mod recursive;
mod renames;
mod session;
use super::commit_tree;
pub(crate) use lines::combine_lines;
pub(super) use renames::merge_snapshots;
pub use session::{resolve, Resolve};

#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("step").required(true).args(["name","resume","abort"])))]
pub struct Merge {
    name: Option<String>,
    /// Follow renames, combine disjoint edits and record conflicts in the index.
    #[arg(long, requires = "name")]
    lines: bool,
    /// Publish a resolved line merge.
    #[arg(long = "continue")]
    resume: bool,
    /// Restore the original index without touching the working files.
    #[arg(long)]
    abort: bool,
}
use cogit::branch;
use cogit::graph::CommitGraph;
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
    tips: &[ObjectId],
) -> io::Result<BTreeSet<ObjectId>> {
    let mut result = BTreeSet::new();
    let mut visit = tips.to_vec();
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

fn best_bases(
    repo: &Repository,
    graph: &mut Graph,
    ours: &[ObjectId],
    theirs: ObjectId,
) -> io::Result<BTreeSet<ObjectId>> {
    let left = ancestors(repo, graph, ours)?;
    let right = ancestors(repo, graph, &[theirs])?;
    let mut best: BTreeSet<_> = left.intersection(&right).copied().collect();
    // Every ancestor of a common node is common too. Remove all direct parents
    // of common nodes, leaving only maximal common nodes, regardless of dates.
    for id in left.intersection(&right) {
        for parent in &graph[id] {
            best.remove(parent);
        }
    }
    Ok(best)
}

pub fn bases(left: &str, right: &str, all: bool) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let id = |name| repo.peeled_revision(name).map(|pair| pair.0);
    let best = best_bases(&repo, &mut Graph::new(), &[id(left)?], id(right)?)?;
    if !all || best.is_empty() {
        unique(&best)?;
    }
    Ok(best
        .iter()
        .flat_map(|id| format!("{id}\n").into_bytes())
        .collect())
}

fn unique(best: &BTreeSet<ObjectId>) -> io::Result<ObjectId> {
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

fn read(repo: &Repository, id: ObjectId) -> io::Result<Snapshot> {
    snapshot::from_commit(repo, id)
        .map_err(|e| io::Error::other(format!("merge conflict or unsupported tree: {e}")))
}

pub fn merge(args: Merge) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let Some(name) = args.name.as_deref() else {
        return session::finish(&repo, args.abort);
    };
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
    let history = CommitGraph::read(&repo).unwrap_or_default();
    let fast_forward = history.ancestry(&repo, ours, theirs)?.found;
    if ours == theirs || (!fast_forward && history.ancestry(&repo, theirs, ours)?.found) {
        return Ok(b"Already up to date\n".to_vec());
    }
    let (id, action) = if fast_forward {
        read(&repo, theirs)?;
        (theirs, "Fast-forward")
    } else {
        let mut graph = Graph::new();
        let best = best_bases(&repo, &mut graph, &[ours], theirs)?;
        let merged = if args.lines {
            let incoming = read(&repo, theirs)?;
            let original = recursive::consolidate(&repo, &mut graph, &best)?;
            // A conflict stops before checkout. Reject obstructed incoming
            // names before installing a session as well as at final checkout.
            for path in incoming.keys() {
                if !original.contains_key(path)
                    && !ws.index.contains_key(path)
                    && cogit::work::file(&repo, path)?.is_some()
                {
                    return Err(io::Error::other(format!(
                        "untracked merge destination {:?}; move it aside before retrying",
                        String::from_utf8_lossy(path)
                    )));
                }
            }
            let stages = merge_snapshots(&repo, &original, &ws.index, &incoming)?;
            if stages.keys().any(|(_, n)| *n != 0) {
                return session::stop(&repo, ws, name, theirs, stages);
            }
            session::resolved(stages)?
        } else {
            combine(
                &read(&repo, unique(&best)?)?,
                &ws.index,
                &read(&repo, theirs)?,
            )?
        };
        let tree = snapshot::write_tree(&repo, &merged)?;
        let id = commit_tree::create(
            &repo,
            tree,
            vec![ours, theirs],
            vec![format!("Merge branch '{name}'")],
        )?;
        (id, "Merged")
    };
    ws.checkout(Movement::Advance(id, &source))?;
    Ok(format!("{action} {id}\n").into_bytes())
}
