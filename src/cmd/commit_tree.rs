use chrono::DateTime;
use cogit::object::commit::{Commit, Signature};
use cogit::object::store::ObjectStore;
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use std::env;
use std::io::{self, Read};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn commit_tree(
    tree: ObjectId,
    parents: Vec<ObjectId>,
    messages: Vec<String>,
) -> io::Result<ObjectId> {
    let store = ObjectStore::new(Repository::discover(".")?.git_dir().join("objects"));
    if !matches!(store.read(&tree)?, Object::Tree(_)) {
        return Err(input("commit-tree requires a tree object"));
    }
    for parent in &parents {
        if !matches!(store.read(parent)?, Object::Commit(_)) {
            return Err(input("each -p must name a commit"));
        }
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| input("invalid system time"))?
        .as_secs();
    let author = identity("AUTHOR", now)?;
    let committer = identity("COMMITTER", now)?;
    let mut message = Vec::new();
    if messages.is_empty() {
        io::stdin().read_to_end(&mut message)?;
    } else {
        for text in messages {
            if !message.is_empty() {
                message.push(b'\n');
            }
            message.extend_from_slice(text.as_bytes());
            if !message.is_empty() && !message.ends_with(b"\n") {
                message.push(b'\n');
            }
        }
    }
    let commit = Commit::new(tree, parents, author, committer, message)?;
    store.write(&Object::Commit(commit))
}

fn identity(role: &str, now: u64) -> io::Result<Signature> {
    let required = |key| {
        let variable = format!("GIT_{role}_{key}");
        env::var(&variable).map_err(|_| {
            input(format!(
                "set {variable} to a UTF-8 value before using commit-tree"
            ))
        })
    };
    let name = required("NAME")?;
    let email = required("EMAIL")?;
    let date = match env::var(format!("GIT_{role}_DATE")) {
        Err(env::VarError::NotPresent) => format!("{now} +0000"),
        Err(_) => return Err(input("invalid Git date encoding")),
        Ok(value) => match DateTime::parse_from_rfc3339(&value) {
            Ok(date) => format!("{} {}", date.timestamp(), date.format("%z")),
            Err(_) => value.strip_prefix('@').unwrap_or(&value).to_owned(),
        },
    };
    Signature::new(&name, &email, &date)
}

fn input(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
