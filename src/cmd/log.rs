use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use std::collections::{HashSet, VecDeque};
use std::io::{self, Write};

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
