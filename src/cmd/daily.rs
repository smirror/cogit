use super::commit_tree;
use cogit::index::{self, Snapshot, Tracked};
use cogit::object::tree::quote_name;
use cogit::repository::Repository;
use cogit::workspace::Workspace;
use cogit::{snapshot, stage, work};
use similar::TextDiff;
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::PathBuf;

pub fn save(message: String, paths: &[PathBuf], index_only: bool) -> io::Result<Vec<u8>> {
    if message.trim().is_empty() {
        return Err(io::Error::other(
            "supply a non-empty message: cogit save \"message\"",
        ));
    }
    let repo = Repository::discover(".")?;
    let ws = Workspace::begin(&repo)?;
    let parent = snapshot::from_tip(&repo, ws.head.id)?;
    if !parent.is_empty() && !repo.git_dir().join("index").try_exists()? {
        return Err(io::Error::other(
            "missing index; refusing to record deletions",
        ));
    }
    let legacy = index_only || stage::has_picks(&parent, &ws.index);
    let (entries, next) = if legacy {
        if !paths.is_empty() || ws.index.values().any(|entry| entry.intent) {
            return Err(io::Error::other("cannot mix picked content and tracking; review 'cogit diff --cached' and unpick first"));
        }
        (ws.index.clone(), ws.index.clone())
    } else {
        stage::prepare_save(&repo, &parent, &ws.index, paths)?
    };
    if entries == parent {
        return Err(io::Error::other(if legacy {
            "nothing picked"
        } else {
            "no tracked changes to save; use 'cogit track <path>' for new files"
        }));
    }
    let tree = snapshot::write_tree(&repo, &entries)?;
    let id = commit_tree::create(&repo, tree, ws.head.id.into_iter().collect(), vec![message])?;
    ws.save(id, next)?;
    if legacy && !index_only {
        eprintln!("cogit: saved existing picks only; later edits remain on disk");
    }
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

/// The everyday view compares working files with HEAD. Old picks retain
/// their two-part view until they are saved or explicitly unpicked.
pub fn status(overview: bool) -> io::Result<Vec<u8>> {
    status_in(&Repository::discover(".")?, overview)
}

pub fn status_in(repo: &Repository, overview: bool) -> io::Result<Vec<u8>> {
    let tip = repo.resolve_ref("HEAD")?;
    let head = snapshot::from_tip(repo, tip.id)?;
    let index = index::read(repo)?;
    let paths = work::paths(repo)?;
    let current = work::tracked(repo, &index, &paths)?;
    let ignore = work::Ignore::load(repo)?;
    let mut out = Vec::new();
    let legacy = stage::has_picks(&head, &index);
    let mut pending = Vec::new();
    let mut remaining = Vec::new();
    let mut missing = false;
    for p in union(&head, &index) {
        let saved = head.get(p);
        let entry = index.get(p).filter(|item| !item.intent);
        let a = change(saved, entry);
        let b = if saved.is_none() && entry.is_none() && !current.contains_key(p) {
            missing = true;
            b'!'
        } else {
            change(entry, current.get(p))
        };
        if overview && !legacy {
            let kind = if !index.contains_key(p) && paths.contains(p) {
                b'F'
            } else if b == b'!' {
                b'!'
            } else {
                change(saved, current.get(p))
            };
            describe(&mut pending, kind, p)?;
        } else if overview {
            describe(&mut pending, a, p)?;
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
            if legacy || !head.contains_key(p) {
                describe(&mut remaining, b'?', p)?;
            }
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
    if pending.is_empty() && remaining.is_empty() {
        if tip.id.is_none() {
            writeln!(
                out,
                "No saves yet. Create a file, then run 'cogit track <path>'."
            )?;
        } else {
            writeln!(out, "Working tree clean.")?;
        }
        return Ok(out);
    }
    if !pending.is_empty() {
        writeln!(
            out,
            "\n{}:",
            if legacy {
                "Picked for save"
            } else {
                "Tracked changes"
            }
        )?;
        out.extend(&pending);
    }
    if !remaining.is_empty() {
        writeln!(
            out,
            "\n{}:",
            if legacy { "Not picked" } else { "Untracked" }
        )?;
        out.extend(&remaining);
    }
    writeln!(out, "\nNext:")?;
    if legacy {
        writeln!(out, "  cogit unpick <path>   Keep the file, undo the pick")?;
        writeln!(out, "  cogit save \"message\"  Record picked changes")?;
    } else {
        if !remaining.is_empty() {
            writeln!(out, "  cogit track <path>    Start tracking a new file")?;
        }
        if missing {
            writeln!(
                out,
                "  Recreate missing new files or use 'cogit forget <path>'."
            )?;
        } else if !pending.is_empty() {
            writeln!(out, "  cogit diff            Review tracked changes")?;
            writeln!(out, "  cogit save \"message\"  Save tracked changes")?;
        }
    }
    Ok(out)
}

fn describe(out: &mut Vec<u8>, kind: u8, path: &[u8]) -> io::Result<()> {
    let label = match kind {
        b'A' | b'?' => "New",
        b'M' => "Modified",
        b'D' => "Deleted",
        b'F' => "Forgotten",
        b'!' => "Missing",
        _ => return Ok(()),
    };
    write!(out, "  {label:<10}")?;
    quote_name(out, path)?;
    out.push(b'\n');
    Ok(())
}

pub fn diff(cached: bool, name_status: bool, revision: Option<&str>) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let index = index::read(&repo)?;
    let head = snapshot::head(&repo)?;
    let (old, new) = if cached {
        (
            head,
            index.into_iter().filter(|(_, item)| !item.intent).collect(),
        )
    } else {
        let current = work::tracked(&repo, &index, &work::paths(&repo)?)?;
        let old = if let Some(rev) = revision {
            snapshot::from_commit(&repo, repo.revision(rev)?.0)?
        } else if stage::has_picks(&head, &index) {
            index
        } else {
            head
        };
        (old, current)
    };
    let mode = if name_status {
        DiffMode::NameStatus
    } else if cached {
        DiffMode::Stored
    } else {
        DiffMode::Worktree
    };
    let mut out = Vec::new();
    append_diff(&mut out, &repo, &old, &new, mode)?;
    Ok(out)
}

pub(super) enum DiffMode {
    NameStatus,
    Stored,
    Worktree,
}

pub(super) fn append_diff(
    out: &mut Vec<u8>,
    repo: &Repository,
    old: &Snapshot,
    new: &Snapshot,
    mode: DiffMode,
) -> io::Result<()> {
    for path in union(old, new) {
        let a = old.get(path);
        let b = new.get(path);
        let kind = change(a, b);
        if kind == b' ' {
            continue;
        }
        if matches!(mode, DiffMode::NameStatus) {
            out.extend([kind, b'\t']);
            quote_name(out, path)?;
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
            Some(t) if matches!(mode, DiffMode::Stored) => Some(repo.objects().read_blob(&t.id)?),
            Some(t) => match work::file(repo, path)? {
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
    Ok(())
}
