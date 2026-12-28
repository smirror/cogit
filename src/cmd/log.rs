use super::daily::{append_diff, DiffMode};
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
    let (id, object) = repo.revision(revision)?;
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

/// Breadth first in parent order. Keep output private until every reachable
/// commit has been verified: a missing parent is not the end of history.
pub fn log(revision: &str, oneline: bool, graph: bool) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let store = repo.objects();
    let (start, object) = repo.revision(revision)?;
    let mut current = (start, object);
    let mut seen = HashSet::from([start]);
    let mut pending = VecDeque::<ObjectId>::new();
    let mut nodes = HashMap::new();
    let mut output = Vec::new();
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
        if graph {
            nodes.insert(id, commit);
        } else if oneline {
            write!(output, "{id} ")?;
            output.extend_from_slice(commit.message().split(|&b| b == b'\n').next().unwrap());
            output.push(b'\n');
        } else {
            write_commit(&mut output, id, &commit)?;
        }
        let Some(next) = pending.pop_front() else {
            return if graph {
                draw(start, nodes)
            } else {
                Ok(output)
            };
        };
        current = (next, store.read(&next)?);
    }
}
