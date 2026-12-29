//! Logical names alone are insufficient: deleting a loose ref can uncover
//! its packed predecessor, and the old side of a deleted reflog is still live.
use super::{invalid, Inventory, ObjectId, Repository, Roots};
use crate::{graph::CommitGraph, index, refs};
use std::{fs, io};

fn bad() -> io::Error {
    invalid("invalid or unsupported GC root record")
}

fn oid(s: &str) -> io::Result<ObjectId> {
    s.parse().map_err(|_| bad())
}

fn reference(roots: &mut Roots, name: &str, id: ObjectId) -> io::Result<()> {
    let backup = name.strip_prefix("refs/cogit/backup/");
    if backup.is_some_and(|expected| expected != id.to_string()) {
        return Err(bad());
    }
    let commit = name == "HEAD" || name.starts_with("refs/heads/") || backup.is_some();
    roots.insert((id, commit.then_some("commit")));
    Ok(())
}

fn packed(repo: &Repository, roots: &mut Roots) -> io::Result<()> {
    // ref_names already validated the complete format, ordering and names.
    let text = fs::read_to_string(repo.git_dir().join("packed-refs"))?;
    let mut lines = text.lines().filter(|l| !l.starts_with('#')).peekable();
    while let Some(line) = lines.next() {
        let (raw, name) = line.split_once(' ').ok_or_else(bad)?;
        let id = oid(raw)?;
        reference(roots, name, id)?;
        if let Some(line) = lines.next_if(|l| l.starts_with('^')) {
            let target = oid(&line[1..])?;
            if repo.peel(id, repo.objects().read(&id)?)?.0 != target || target == id {
                return Err(bad());
            }
        }
    }
    Ok(())
}

fn reflog(repo: &Repository, path: &str, name: &str, roots: &mut Roots) -> io::Result<()> {
    refs::validate(name)?;
    repo.reflog(name)?; // validate identities, delimiters and complete lines
    for line in fs::read_to_string(repo.git_dir().join(path))?.lines() {
        let mut fields = line.split(' ');
        for _ in 0..2 {
            let id = oid(fields.next().ok_or_else(bad)?)?;
            if id.as_bytes() != &[0; 20] {
                roots.insert((id, None));
            }
        }
    }
    Ok(())
}

fn take<'a>(data: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
    let (head, tail) = data.split_at_checked(n).ok_or_else(bad)?;
    *data = tail;
    Ok(head)
}

fn word(data: &mut &[u8]) -> io::Result<usize> {
    Ok(u32::from_be_bytes(take(data, 4)?.try_into().unwrap()) as usize)
}

fn field<'a>(data: &mut &'a [u8], end: u8) -> io::Result<&'a [u8]> {
    let n = data.iter().position(|&b| b == end).ok_or_else(bad)?;
    Ok(&take(data, n + 1)?[..n])
}

fn count(bytes: &[u8]) -> io::Result<usize> {
    std::str::from_utf8(bytes)
        .map_err(|_| bad())?
        .parse()
        .map_err(|_| bad())
}

fn cache_tree(mut data: &[u8], roots: &mut Roots) -> io::Result<()> {
    let mut nodes = 1usize;
    let mut root = true;
    while nodes != 0 {
        let name = field(&mut data, 0)?;
        if name.is_empty() != root || name.contains(&b'/') {
            return Err(bad());
        }
        root = false;
        let entries = field(&mut data, b' ')?;
        nodes = (nodes - 1)
            .checked_add(count(field(&mut data, b'\n')?)?)
            .ok_or_else(bad)?;
        if entries != b"-1" {
            count(entries)?;
            let id = ObjectId::from_bytes(take(&mut data, 20)?.try_into().unwrap());
            roots.insert((id, Some("tree")));
        }
    }
    if !data.is_empty() {
        return Err(bad());
    }
    Ok(())
}

// The index reader validates records, checksum and split overlay but can skip
// optional extensions. A collector must not skip e.g. resolve-undo (REUC).
fn extensions(bytes: &[u8], shared: bool, roots: &mut Roots) -> io::Result<()> {
    let mut data = bytes
        .get(8..bytes.len().saturating_sub(20))
        .ok_or_else(bad)?;
    for _ in 0..word(&mut data)? {
        let entry = take(&mut data, 62)?;
        let extra = if entry[60] & 0x40 != 0 { 2 } else { 0 };
        take(&mut data, extra)?;
        let length = 62 + extra + field(&mut data, 0)?.len() + 1;
        take(&mut data, length.next_multiple_of(8) - length)?;
    }
    while !data.is_empty() {
        let signature = take(&mut data, 4)?;
        let n = word(&mut data)?;
        let payload = take(&mut data, n)?;
        match signature {
            b"TREE" => cache_tree(payload, roots)?,
            b"link" if !shared => (),
            _ => return Err(invalid("unsupported index extension during GC")),
        }
    }
    Ok(())
}

pub(super) fn collect(repo: &Repository, files: &Inventory) -> io::Result<Roots> {
    let mut roots = Roots::new();
    let head = repo.resolve_ref("HEAD")?;
    if let Some(id) = head.id {
        reference(&mut roots, "HEAD", id)?;
    } else if !head.target().starts_with("refs/heads/") {
        return Err(bad());
    }
    for name in repo.ref_names("refs")? {
        reference(
            &mut roots,
            &name,
            repo.resolve_ref(&name)?.id.ok_or_else(bad)?,
        )?;
    }
    if files.contains_key("packed-refs") {
        packed(repo, &mut roots)?;
    }
    if files.contains_key("index") {
        let entries = index::read_stages(repo)?;
        roots.extend(entries.values().map(|e| (e.id, Some("blob"))));
        extensions(&fs::read(repo.git_dir().join("index"))?, false, &mut roots)?;
    } else {
        index::read_for_update(repo)?; // refuses a missing nonempty index
    }
    if files.contains_key("objects/info/commit-graph")
        || files.contains_key("commit-graph.checksum")
    {
        CommitGraph::verify(repo)?;
        if files.contains_key("commit-graph.checksum") {
            let graph = fs::read(repo.git_dir().join("objects/info/commit-graph"))?;
            let receipt = fs::read(repo.git_dir().join("commit-graph.checksum"))?;
            if receipt.len() != 20 || !graph.ends_with(&receipt) {
                return Err(bad());
            }
        }
    }
    let mut operations = std::collections::BTreeSet::new();
    for (path, stamp) in files {
        if stamp.directory {
            continue;
        }
        if let Some(id) = path.strip_prefix("operation-") {
            operations.insert(id);
        } else if let Some(name) = path.strip_prefix("logs/") {
            reflog(repo, path, name, &mut roots)?;
        } else if let Some(id) = path.strip_prefix("sharedindex.") {
            let bytes = fs::read(repo.git_dir().join(path))?;
            if !bytes.ends_with(oid(id)?.as_bytes()) {
                return Err(bad());
            }
            let entries = index::decode(&bytes)?;
            roots.extend(entries.values().map(|e| (e.id, Some("blob"))));
            extensions(&bytes, true, &mut roots)?;
        }
    }
    repo.operation_roots(&operations, files.contains_key("operations"), &mut roots)?;
    Ok(roots)
}
