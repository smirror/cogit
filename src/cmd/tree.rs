use cogit::object::store::ObjectStore;
use cogit::object::tree::{Entry, Mode, Tree};
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use std::io::{self, Read};

pub fn ls_tree(id: &ObjectId, nul: bool) -> io::Result<Vec<u8>> {
    let store = ObjectStore::new(Repository::discover(".")?.git_dir().join("objects"));
    let object = match store.read(id)? {
        Object::Commit(commit) => store.read(&commit.tree())?,
        other => other,
    };
    match object {
        Object::Tree(tree) => tree.listing(nul),
        _ => Err(invalid("ls-tree expects a tree or commit ID")),
    }
}

pub fn mk_tree(nul: bool) -> io::Result<ObjectId> {
    let store = ObjectStore::new(Repository::discover(".")?.git_dir().join("objects"));
    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input)?;
    let delimiter = if nul { 0 } else { b'\n' };
    let mut entries = Vec::new();
    for line in input.split_inclusive(|&c| c == delimiter) {
        let line = line.strip_suffix(&[delimiter]).unwrap_or(line);
        let mut parts = line.splitn(2, |&c| c == b'\t');
        let header = parts.next().unwrap();
        let name = parts
            .next()
            .ok_or_else(|| invalid("expected <mode> <type> <oid> TAB <name>"))?;
        if !nul && name.starts_with(b"\"") {
            return Err(invalid("use ls-tree -z and mktree -z for quoted names"));
        }
        let mut fields = header.split(|&c| c == b' ');
        let mode = match fields.next().unwrap() {
            b"040000" => Mode::Directory,
            raw => Mode::parse(raw)?,
        };
        if fields.next() != Some(mode.kind().as_bytes()) {
            return Err(invalid("tree entry type does not match its mode"));
        }
        let id = fields
            .next()
            .and_then(|s| std::str::from_utf8(s).ok())
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| invalid("expected a full object ID"))?;
        if fields.next().is_some() || store.read(&id)?.kind() != mode.kind() {
            return Err(invalid("invalid entry or referenced object type"));
        }
        entries.push(Entry {
            mode,
            id,
            name: name.to_vec(),
        });
    }
    store.write(&Object::Tree(Tree::new(entries)?))
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}
