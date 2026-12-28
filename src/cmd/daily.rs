use super::commit_tree;
use cogit::index::{self, IndexLock, Snapshot, Tracked};
use cogit::object::tree::quote_name;
use cogit::repository::Repository;
use cogit::{snapshot, work};
use similar::TextDiff;
use std::collections::BTreeSet;
use std::io::{self, Write};

pub fn commit(message: String) -> io::Result<Vec<u8>> {
    if message.trim().is_empty() {
        return Err(io::Error::other(
            "supply a non-empty message: cogit save \"message\"",
        ));
    }
    let repo = Repository::discover(".")?;
    let _guard = cogit::workspace::guard(&repo, false)?;
    let _lock = IndexLock::acquire(&repo)?;
    let before = repo.resolve_ref("HEAD")?;
    let entries = index::read(&repo)?;
    let parent = snapshot::from_tip(&repo, before.id)?;
    if entries == parent {
        return Err(io::Error::other(
            "nothing picked; use 'cogit pick <path>' before saving",
        ));
    }
    let tree = snapshot::write_tree(&repo, &entries)?;
    let id = commit_tree::create(&repo, tree, before.id.into_iter().collect(), vec![message])?;
    if index::read(&repo)? != entries {
        return Err(io::Error::other("index changed during commit; retry"));
    }
    repo.update_resolved(&before, id)?;
    Ok(format!("{id}\n").into_bytes())
}

fn change(a: Option<&Tracked>, b: Option<&Tracked>) -> u8 {
    match (a, b) {
        (None, Some(_)) => b'A',
        (Some(_), None) => b'D',
        _ if a != b => b'M',
        _ => b' ',
    }
}
fn union<'a>(a: &'a Snapshot, b: &'a Snapshot) -> BTreeSet<&'a Vec<u8>> {
    a.keys().chain(b.keys()).collect()
}

/// Bare `cogit` explains the same two comparisons as the compact `status`.
pub fn status(overview: bool) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let tip = repo.resolve_ref("HEAD")?;
    let head = snapshot::from_tip(&repo, tip.id)?;
    let index = index::read(&repo)?;
    let paths = work::paths(&repo)?;
    let current = work::tracked(&repo, &index, &paths)?;
    let ignore = work::Ignore::load(&repo)?;
    let mut out = Vec::new();
    let mut picked = Vec::new();
    let mut remaining = Vec::new();
    for p in union(&head, &index) {
        let a = change(head.get(p), index.get(p));
        let b = change(index.get(p), current.get(p));
        if overview {
            describe(&mut picked, a, p)?;
            describe(&mut remaining, b, p)?;
        } else if [a, b] != *b"  " {
            out.extend([a, b, b' ']);
            quote_name(&mut out, p)?;
            out.push(b'\n');
        }
    }
    for p in paths
        .iter()
        .filter(|p| !index.contains_key(*p) && !ignore.matches(p))
    {
        if overview {
            describe(&mut remaining, b'?', p)?;
        } else {
            out.extend(b"?? ");
            quote_name(&mut out, p)?;
            out.push(b'\n');
        }
    }
    if !overview {
        return Ok(out);
    }
    if let Some(branch) = tip.target().strip_prefix("refs/heads/") {
        writeln!(out, "Branch: {branch}")?;
    } else if let Some(id) = tip.id {
        writeln!(out, "HEAD: {id}")?;
    } else {
        writeln!(out, "HEAD: {}", tip.target())?;
    }
    if picked.is_empty() && remaining.is_empty() {
        if tip.id.is_none() {
            writeln!(
                out,
                "No saves yet. Create a file, then run 'cogit pick <path>'."
            )?;
        } else {
            writeln!(out, "Working tree clean.")?;
        }
        return Ok(out);
    }
    if !picked.is_empty() {
        writeln!(out, "\nPicked for save:")?;
        out.extend(&picked);
    }
    if !remaining.is_empty() {
        writeln!(out, "\nNot picked:")?;
        out.extend(&remaining);
    }
    writeln!(out, "\nNext:")?;
    if !remaining.is_empty() {
        writeln!(out, "  cogit pick <path>     Include the current version")?;
    }
    if !picked.is_empty() {
        writeln!(out, "  cogit unpick <path>   Keep the file, undo the pick")?;
        writeln!(out, "  cogit save \"message\"  Record picked changes")?;
    }
    Ok(out)
}

fn describe(out: &mut Vec<u8>, kind: u8, path: &[u8]) -> io::Result<()> {
    let label = match kind {
        b'A' | b'?' => "New",
        b'M' => "Modified",
        b'D' => "Deleted",
        _ => return Ok(()),
    };
    write!(out, "  {label:<10}")?;
    quote_name(out, path)?;
    out.push(b'\n');
    Ok(())
}

pub fn diff(cached: bool, name_status: bool) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let index = index::read(&repo)?;
    let (old, new) = if cached {
        (snapshot::head(&repo)?, index)
    } else {
        let current = work::tracked(&repo, &index, &work::paths(&repo)?)?;
        (index, current)
    };
    let mut out = Vec::new();
    for path in union(&old, &new) {
        let a = old.get(path);
        let b = new.get(path);
        let kind = change(a, b);
        if kind == b' ' {
            continue;
        }
        if name_status {
            out.extend([kind, b'\t']);
            quote_name(&mut out, path)?;
            out.push(b'\n');
            continue;
        }
        let mut label = Vec::new();
        quote_name(&mut label, path)?;
        let label = String::from_utf8(label).unwrap(); // quote_name emits ASCII
        writeln!(out, "diff --git a/{label} b/{label}")?;
        match (a, b) {
            (Some(f), None) => writeln!(out, "deleted file mode {}", f.mode.raw())?,
            (None, Some(f)) => writeln!(out, "new file mode {}", f.mode.raw())?,
            (Some(x), Some(y)) if x.mode != y.mode => {
                writeln!(out, "old mode {}\nnew mode {}", x.mode.raw(), y.mode.raw())?
            }
            _ => (),
        }
        let left = a.map(|t| repo.objects().read_blob(&t.id)).transpose()?;
        let right = match b {
            None => None,
            Some(t) if cached => Some(repo.objects().read_blob(&t.id)?),
            Some(t) => match work::file(&repo, path)? {
                Some((actual, blob)) if actual == *t => Some(blob),
                _ => return Err(io::Error::other("worktree changed during diff; retry")),
            },
        };
        let from = left.as_ref().map_or(&[][..], |b| b.content());
        let to = right.as_ref().map_or(&[][..], |b| b.content());
        if from == to {
            continue;
        }
        let text = |bytes: &[u8]| !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok();
        if !text(from) || !text(to) {
            writeln!(out, "Binary files differ: {label}")?;
            continue;
        }
        let old_label = if a.is_none() {
            "/dev/null".into()
        } else {
            format!("a/{label}")
        };
        let new_label = if b.is_none() {
            "/dev/null".into()
        } else {
            format!("b/{label}")
        };
        let lines = TextDiff::from_lines(
            std::str::from_utf8(from).unwrap(),
            std::str::from_utf8(to).unwrap(),
        );
        write!(
            out,
            "{}",
            lines.unified_diff().header(&old_label, &new_label)
        )?;
    }
    Ok(out)
}
