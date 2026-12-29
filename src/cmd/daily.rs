use super::commit_tree;
use cogit::delta_diff::{self, Algorithm};
use cogit::index::{self, Snapshot, Tracked};
use cogit::object::tree::quote_name;
use cogit::repository::Repository;
use cogit::workspace::Workspace;
use cogit::{snapshot, stage, work};
use std::collections::{BTreeMap, BTreeSet};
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
    let selected = paths
        .iter()
        .map(|path| work::relative(&repo, path))
        .collect::<io::Result<Vec<_>>>()?;
    let mut picked = false;
    let id = ws.prepare_and_save(&selected, |head, index| {
        let stage::SavePlan { tree, next, legacy } =
            stage::plan_save(&repo, head.id, index, paths, index_only)?;
        picked = legacy;
        let id = commit_tree::create(&repo, tree, head.id.into_iter().collect(), vec![message])?;
        Ok((id, next))
    })?;
    if picked && !index_only {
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

pub fn diff(
    cached: bool,
    name_status: bool,
    revision: Option<&str>,
    algorithm: Algorithm,
    find_renames: bool,
) -> io::Result<Vec<u8>> {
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
            snapshot::from_commit(&repo, repo.peeled_revision(rev)?.0)?
        } else if stage::has_picks(&head, &index) {
            index
        } else {
            head
        };
        (old, current)
    };
    let mode = DiffMode::Review {
        cached,
        name_status,
        algorithm,
        find_renames,
    };
    let mut out = Vec::new();
    append_diff(&mut out, &repo, &old, &new, mode)?;
    Ok(out)
}

pub(super) enum DiffMode {
    /// `show` always compares two saved trees with default options.
    Stored,
    Review {
        cached: bool,
        name_status: bool,
        algorithm: Algorithm,
        find_renames: bool,
    },
}

pub(super) fn append_diff(
    out: &mut Vec<u8>,
    repo: &Repository,
    old: &Snapshot,
    new: &Snapshot,
    mode: DiffMode,
) -> io::Result<()> {
    let (stored, name_status, algorithm, find_renames) = match mode {
        DiffMode::Stored => (true, false, Algorithm::Myers, false),
        DiffMode::Review {
            cached,
            name_status,
            algorithm,
            find_renames,
        } => (cached, name_status, algorithm, find_renames),
    };
    let read_new = |path: &[u8], entry: &Tracked| {
        if stored {
            return repo.objects().read_blob(&entry.id);
        }
        match work::file(repo, path)? {
            Some((actual, blob)) if actual == *entry => Ok(blob),
            _ => Err(io::Error::other("worktree changed during diff; retry")),
        }
    };
    let mut paths: BTreeSet<_> = old.keys().chain(new.keys()).map(Vec::as_slice).collect();
    let mut moves = BTreeMap::new();
    if find_renames {
        for rename in delta_diff::renames(old, new, |path, entry| {
            if old.contains_key(path) {
                repo.objects().read_blob(&entry.id)
            } else {
                read_new(path, entry)
            }
        })? {
            paths.remove(rename.from);
            moves.insert(rename.to, rename);
        }
    }
    for path in paths {
        let rename = moves.get(path);
        let source = rename.map_or(path, |r| r.from);
        let a = old.get(source);
        let b = new.get(path);
        if a == b && rename.is_none() {
            continue;
        }
        if name_status {
            if let Some(r) = rename {
                write!(out, "R{:03}\t", r.percent)?;
                quote_name(out, source)?;
                out.push(b'\t');
            } else {
                out.extend([change(a, b), b'\t']);
            }
            quote_name(out, path)?;
            out.push(b'\n');
            continue;
        }
        let left = quoted(&[b"a/", source].concat())?;
        let right = quoted(&[b"b/", path].concat())?;
        writeln!(out, "diff --git {left} {right}")?;
        match (a, b) {
            (Some(f), None) => writeln!(out, "deleted file mode {}", f.mode.raw())?,
            (None, Some(f)) => writeln!(out, "new file mode {}", f.mode.raw())?,
            (Some(x), Some(y)) if x.mode != y.mode => {
                writeln!(out, "old mode {}\nnew mode {}", x.mode.raw(), y.mode.raw())?
            }
            _ => (),
        }
        if let Some(r) = rename {
            writeln!(out, "similarity index {}%", r.percent)?;
            writeln!(out, "rename from {}", quoted(source)?)?;
            writeln!(out, "rename to {}", quoted(path)?)?;
        }
        let before = a.map(|t| repo.objects().read_blob(&t.id)).transpose()?;
        let after = b.map(|t| read_new(path, t)).transpose()?;
        let from = before.as_ref().map_or(&[][..], |b| b.content());
        let to = after.as_ref().map_or(&[][..], |b| b.content());
        if from == to {
            continue;
        }
        if !delta_diff::is_text(from) || !delta_diff::is_text(to) {
            writeln!(out, "Binary files differ: {}", quoted(path)?)?;
            continue;
        }
        for (prefix, label) in [("---", a.map(|_| &left)), ("+++", b.map(|_| &right))] {
            let name = label.map_or("/dev/null", String::as_str);
            // A tab separates a filename containing spaces from a timestamp.
            let tab = if name.contains(' ') { "\t" } else { "" };
            writeln!(out, "{prefix} {name}{tab}")?;
        }
        hunks(out, from, to, algorithm)?;
    }
    Ok(())
}

fn quoted(path: &[u8]) -> io::Result<String> {
    let mut bytes = Vec::new();
    quote_name(&mut bytes, path)?;
    Ok(String::from_utf8(bytes).expect("quote_name emits ASCII"))
}

fn hunk_range(start: usize, end: usize) -> String {
    match end - start {
        0 => format!("{start},0"),
        1 => (start + 1).to_string(),
        len => format!("{},{len}", start + 1),
    }
}

fn emit(out: &mut Vec<u8>, prefix: u8, lines: &[&[u8]]) {
    for line in lines {
        out.push(prefix);
        out.extend_from_slice(line);
        if !line.ends_with(b"\n") {
            out.extend_from_slice(b"\n\\ No newline at end of file\n");
        }
    }
}

fn hunks(out: &mut Vec<u8>, from: &[u8], to: &[u8], algorithm: Algorithm) -> io::Result<()> {
    const CONTEXT: usize = 3;
    let old = delta_diff::lines(from);
    let new = delta_diff::lines(to);
    let edits = delta_diff::edits(&old, &new, algorithm);
    // Context touching the next hunk belongs to one continuous range.
    for group in edits.chunk_by(|a, b| b.old.start - a.old.end <= 2 * CONTEXT) {
        let first = &group[0];
        let last = &group[group.len() - 1];
        let mut pos = first.old.start.saturating_sub(CONTEXT);
        let end = (last.old.end + CONTEXT).min(old.len());
        let left = hunk_range(pos, end);
        let right = hunk_range(
            first.new.start.saturating_sub(CONTEXT),
            (last.new.end + CONTEXT).min(new.len()),
        );
        writeln!(out, "@@ -{left} +{right} @@")?;
        for edit in group {
            emit(out, b' ', &old[pos..edit.old.start]);
            emit(out, b'-', &old[edit.old.clone()]);
            emit(out, b'+', &new[edit.new.clone()]);
            pos = edit.old.end;
        }
        emit(out, b' ', &old[pos..end]);
    }
    Ok(())
}
