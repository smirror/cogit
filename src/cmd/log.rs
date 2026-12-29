use super::daily::{append_diff, DiffMode};
use cogit::graph::{self, CommitGraph};
use cogit::object::commit::Commit;
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use cogit::snapshot;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Write};

fn write_commit(output: &mut Vec<u8>, id: ObjectId, commit: &Commit) -> io::Result<()> {
    writeln!(output, "commit {id}\ntree {}", commit.tree())?;
    for parent in commit.parents() {
        writeln!(output, "parent {parent}")?;
    }
    writeln!(
        output,
        "author {}\ncommitter {}\n",
        commit.author().as_str(),
        commit.committer().as_str()
    )?;
    for line in commit.message().split_inclusive(|&b| b == b'\n') {
        output.extend_from_slice(b"    ");
        output.extend_from_slice(line);
    }
    if !output.ends_with(b"\n") {
        output.push(b'\n');
    }
    output.push(b'\n');
    Ok(())
}

pub fn show(revision: &str) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let (id, object) = repo.peeled_revision(revision)?;
    let Object::Commit(commit) = object else {
        return Err(io::Error::other(format!("show expected a commit at {id}")));
    };
    let parent = snapshot::from_tip(&repo, commit.parents().first().copied())?;
    let saved = snapshot::from_tree(&repo, commit.tree())?;
    let mut output = Vec::new();
    write_commit(&mut output, id, &commit)?;
    append_diff(&mut output, &repo, &parent, &saved, DiffMode::Stored)?;
    Ok(output)
}

/// Keep a lane for each open line of history. A shared parent is ready
/// only once all its children have been drawn, even for unequal branch lengths.
fn draw(start: ObjectId, mut nodes: HashMap<ObjectId, Commit>) -> io::Result<Vec<u8>> {
    let mut children = HashMap::<ObjectId, usize>::new();
    for commit in nodes.values() {
        for parent in commit.parents() {
            *children.entry(*parent).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    let mut lanes = vec![start];
    while !lanes.is_empty() {
        let col = lanes
            .iter()
            .position(|id| children.get(id).copied().unwrap_or(0) == 0)
            .ok_or_else(|| io::Error::other("cyclic commit graph"))?;
        for i in 0..lanes.len() {
            out.extend(if i == col { b"* " } else { b"| " });
        }
        let id = lanes.remove(col);
        let commit = nodes
            .remove(&id)
            .ok_or_else(|| io::Error::other("missing graph node"))?;
        write!(out, "{id} ")?;
        out.extend_from_slice(commit.message().split(|&b| b == b'\n').next().unwrap());
        out.push(b'\n');
        let mut added = 0;
        for parent in commit.parents() {
            *children.get_mut(parent).unwrap() -= 1;
            if let Some(other) = lanes.iter().position(|id| id == parent) {
                let left = col.min(other);
                writeln!(
                    out,
                    "{}|{}{} {}",
                    "| ".repeat(left),
                    "-".repeat(2 * col.abs_diff(other).saturating_sub(1)),
                    if other < col { "/" } else { "\\" },
                    &parent.to_string()[..8]
                )?;
            } else {
                lanes.insert(col + added, *parent);
                added += 1;
            }
        }
        if added > 1 {
            writeln!(
                out,
                "{}|{}",
                "| ".repeat(col),
                "\\ ".repeat(added - 1).trim_end()
            )?;
        }
    }
    Ok(out)
}

#[derive(Clone, clap::ValueEnum)]
pub enum Split {
    NoMerge,
    Replace,
}

#[derive(clap::Subcommand)]
pub enum GraphCommand {
    /// Rebuild from HEAD and all refs.
    Write {
        /// Include first-parent changed-path Bloom filters.
        #[arg(long)]
        changed_paths: bool,
        /// Walk all reachable commits (the default and only mode).
        #[arg(long)]
        reachable: bool,
        /// Append a layer, or use --split=replace to consolidate all reachable commits.
        #[arg(long, value_enum, num_args = 0..=1, require_equals = true, default_missing_value = "no-merge")]
        split: Option<Split>,
    },
    /// Compare the index with actual commits and changed paths.
    Verify {
        /// Require a split chain rather than auto-detecting the layout.
        #[arg(long)]
        split: bool,
    },
}

pub fn commit_graph(command: GraphCommand) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let n = match command {
        GraphCommand::Write {
            changed_paths,
            split,
            ..
        } => match split {
            Some(mode) => {
                CommitGraph::write_split(&repo, changed_paths, matches!(mode, Split::Replace))?
            }
            None => CommitGraph::write(&repo, changed_paths)?,
        },
        GraphCommand::Verify { split: true } => CommitGraph::verify_split(&repo)?,
        GraphCommand::Verify { split: false } => CommitGraph::verify(&repo)?,
    };
    Ok(format!("commit-graph: {n} commits\n").into_bytes())
}

/// Keep output private until every reachable commit has been verified: a
/// missing parent is not the end of history, even on a Bloom negative.
pub fn log(
    revision: &str,
    oneline: bool,
    draw_graph: bool,
    topo_order: bool,
    path: Option<&std::path::Path>,
) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let store = repo.objects();
    let path = path.map(|p| {
        let bytes = p.as_os_str().as_encoded_bytes();
        bytes.strip_suffix(b"/").unwrap_or(bytes)
    });
    let index = if let Some(key) = path {
        cogit::index::validate_path(key)?;
        CommitGraph::read(&repo).unwrap_or_default()
    } else {
        CommitGraph::default()
    };
    let mut output = Vec::new();
    let mut emit = |id, commit: &Commit| -> io::Result<()> {
        if let Some(key) = path {
            if !index.might_change(id, key) || !graph::path_changed(&repo, commit, key)? {
                return Ok(());
            }
        }
        if oneline {
            write!(output, "{id} ")?;
            output.extend_from_slice(commit.message().split(|&b| b == b'\n').next().unwrap());
            output.push(b'\n');
            Ok(())
        } else {
            write_commit(&mut output, id, commit)
        }
    };
    let (start, object) = repo.peeled_revision(revision)?;
    let mut current = (start, object);
    let mut seen = HashSet::from([start]);
    let mut pending = VecDeque::<ObjectId>::new();
    let mut nodes = HashMap::new();
    loop {
        let (id, object) = current;
        let Object::Commit(commit) = object else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("log expected a commit at {id}"),
            ));
        };
        for &parent in commit.parents() {
            if seen.insert(parent) {
                pending.push_back(parent);
            }
        }
        if draw_graph || topo_order {
            nodes.insert(id, commit);
        } else {
            emit(id, &commit)?;
        }
        let Some(next) = pending.pop_front() else {
            break;
        };
        current = (next, store.read(&next)?);
    }
    if draw_graph {
        return draw(start, nodes);
    }
    if topo_order {
        for id in graph::topological_order(nodes.iter().map(|(&id, c)| (id, c.parents())))? {
            emit(id, &nodes[&id])?;
        }
    }
    Ok(output)
}
