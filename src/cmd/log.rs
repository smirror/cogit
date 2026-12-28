use super::daily::{append_diff, DiffMode};
use cogit::object::commit::Commit;
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use cogit::snapshot;
use std::collections::{HashSet, VecDeque};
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

/// Breadth first in parent order. Keep output private until every reachable
/// commit has been verified: a missing parent is not the end of history.
pub fn log(revision: &str, oneline: bool) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let store = repo.objects();
    let (start, object) = repo.revision(revision)?;
    let mut current = (start, object);
    let mut seen = HashSet::from([start]);
    let mut pending = VecDeque::<ObjectId>::new();
    let mut output = Vec::new();
    loop {
        let (id, object) = current;
        let Object::Commit(commit) = object else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("log expected a commit at {id}"),
            ));
        };
        if oneline {
            write!(output, "{id} ")?;
            output.extend_from_slice(commit.message().split(|&b| b == b'\n').next().unwrap());
            output.push(b'\n');
        } else {
            write_commit(&mut output, id, &commit)?;
        }
        for &parent in commit.parents() {
            if seen.insert(parent) {
                pending.push_back(parent);
            }
        }
        let Some(next) = pending.pop_front() else {
            return Ok(output);
        };
        current = (next, store.read(&next)?);
    }
}
