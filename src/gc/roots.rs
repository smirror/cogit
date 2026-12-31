//! Logical names alone are insufficient: deleting a loose ref can uncover
//! its packed predecessor, and the old side of a deleted reflog is still live.
use super::{invalid, Inventory, ObjectId, Repository, Roots};
use crate::{graph::CommitGraph, index};
use std::{
    fs,
    io::{self, Read},
};

fn bad() -> io::Error {
    invalid("invalid or unsupported GC root record")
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
        let id = repo.hash_kind().parse(raw)?;
        reference(roots, name, id)?;
        if let Some(line) = lines.next_if(|l| l.starts_with('^')) {
            let target = repo.hash_kind().parse(&line[1..])?;
            if repo.peel(id, repo.objects().read(&id)?)?.0 != target || target == id {
                return Err(bad());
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

fn cache_tree(repo: &Repository, mut data: &[u8], roots: &mut Roots) -> io::Result<()> {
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
            let hash = repo.hash_kind();
            let id = hash.from_slice(take(&mut data, hash.len())?)?;
            roots.insert((id, Some("tree")));
        }
    }
    if !data.is_empty() {
        return Err(bad());
    }
    Ok(())
}

fn index_roots(repo: &Repository, bytes: &[u8], shared: bool, roots: &mut Roots) -> io::Result<()> {
    let (entries, tree) = index::for_collection(repo, bytes, shared)?;
    roots.extend(entries.iter().map(|e| (e.id, Some(e.mode.kind()))));
    if let Some(data) = tree {
        cache_tree(repo, &data, roots)?;
    }
    Ok(())
}

// Git reset writes one direct ID. FETCH_HEAD may contain multiple roots,
// including non-commits and not-for-merge records. Preserve opaque descriptions.
pub(super) fn native(
    repo: &Repository,
    files: &Inventory,
    mut visit: impl FnMut(&str, ObjectId, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    for name in ["ORIG_HEAD", "FETCH_HEAD"] {
        let Some(stamp) = files.get(name) else {
            continue;
        };
        if stamp.size > 16 * 1024 * 1024 {
            return Err(bad());
        }
        let mut bytes = Vec::new();
        stamp
            .open(&repo.git_dir().join(name))?
            .take(stamp.size + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 != stamp.size
            || bytes.contains(&0)
            || (name == "ORIG_HEAD" && bytes.is_empty())
        {
            return Err(bad());
        }
        for line in bytes.split_inclusive(|&b| b == b'\n') {
            let (raw, suffix) = line
                .split_at_checked(repo.hash_kind().hex_len())
                .ok_or_else(bad)?;
            let id = repo
                .hash_kind()
                .parse(std::str::from_utf8(raw).map_err(|_| bad())?)?;
            let valid = if name == "ORIG_HEAD" {
                suffix == b"\n" && bytes.len() == line.len()
            } else {
                suffix.ends_with(b"\n")
                    && (suffix.starts_with(b"\t\t") || suffix.starts_with(b"\tnot-for-merge\t"))
            };
            if id.is_zero() || !valid {
                return Err(bad());
            }
            visit(name, id, suffix)?;
        }
    }
    Ok(())
}

pub(super) fn collect(repo: &Repository, files: &Inventory) -> io::Result<Roots> {
    let mut roots = Roots::new();
    native(repo, files, |_, id, _| {
        roots.insert((id, None));
        Ok(())
    })?;
    let head = repo.resolve_ref("HEAD")?;
    if let Some(id) = head.id {
        reference(&mut roots, "HEAD", id)?;
    } else if !head.target().starts_with("refs/heads/") {
        return Err(bad());
    }
    if repo.reftable()? {
        crate::refs::reftable::visit_roots(repo, |name, id, log| {
            if log {
                let commit = name == "HEAD" || name.starts_with("refs/heads/");
                roots.insert((id, commit.then_some("commit")));
                Ok(())
            } else {
                reference(&mut roots, name, id)
            }
        })?;
    } else {
        for name in repo.ref_names("refs")? {
            reference(
                &mut roots,
                &name,
                repo.resolve_ref(&name)?.id.ok_or_else(bad)?,
            )?;
        }
    }
    if files.contains_key("packed-refs") {
        packed(repo, &mut roots)?;
    }
    if files.contains_key("index") {
        index_roots(
            repo,
            &fs::read(repo.git_dir().join("index"))?,
            false,
            &mut roots,
        )?;
    } else {
        index::read_for_update(repo)?; // refuses a missing nonempty index
    }
    let layers = files
        .keys()
        .filter_map(|p| super::inventory::layer_id(p, repo.hash_kind().hex_len()))
        .map(|id| repo.hash_kind().parse(id))
        .collect::<io::Result<Vec<_>>>()?;
    if files.contains_key("objects/info/commit-graph")
        || files.contains_key("objects/info/commit-graphs/commit-graph-chain")
        || files.contains_key("commit-graph.checksum")
        || !layers.is_empty()
    {
        CommitGraph::verify_gc(repo, layers)?;
    }
    let mut operations = std::collections::BTreeSet::new();
    for (path, stamp) in files {
        if stamp.directory {
            continue;
        }
        if let Some(id) = path.strip_prefix("operation-") {
            operations.insert(id);
        } else if let Some(name) = path.strip_prefix("logs/") {
            let commit = name == "HEAD" || name.starts_with("refs/heads/");
            for id in repo.reflog_ids(name)? {
                roots.insert((id, commit.then_some("commit")));
            }
        } else if let Some(id) = path.strip_prefix("sharedindex.") {
            let bytes = fs::read(repo.git_dir().join(path))?;
            if !bytes.ends_with(repo.hash_kind().parse(id)?.as_bytes()) {
                return Err(bad());
            }
            index_roots(repo, &bytes, true, &mut roots)?;
        }
    }
    repo.operation_roots(&operations, files.contains_key("operations"), &mut roots)?;
    Ok(roots)
}
