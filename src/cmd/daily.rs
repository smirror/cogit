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
        let action = if index_only { "commit" } else { "save" };
        return Err(io::Error::other(format!(
            "supply a non-empty message: cogit {action} \"message\""
        )));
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
        let _ = writeln!(
            io::stderr(),
            "cogit: saved existing picks only; later edits remain on disk"
        );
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
    let view = if overview {
        View::Overview
    } else {
        View::Status
    };
    render(&Repository::discover(".")?, view)
}

#[derive(PartialEq)]
enum View {
    Status,
    Overview,
    Context,
}

// Called inside workspace::context's guarded snapshot.
pub fn context_changes(repo: &Repository) -> io::Result<Vec<u8>> {
    render(repo, View::Context)
}

fn render(repo: &Repository, view: View) -> io::Result<Vec<u8>> {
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
    let mut untracked = Vec::new();
    let mut missing = false;
    let mut forgotten = false;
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
        if view != View::Overview && [a, b] != *b"  " {
            out.extend([a, b, b' ']);
            quote_name(&mut out, p)?;
            out.push(b'\n');
        }
        if view == View::Status {
            continue;
        }
        if !legacy {
            let kind = if !index.contains_key(p) && paths.contains(p) {
                forgotten = true;
                b'F'
            } else if b == b'!' {
                b'!'
            } else {
                change(saved, current.get(p))
            };
            describe(&mut pending, kind, p)?;
        } else {
            describe(&mut pending, a, p)?;
            describe(&mut remaining, b, p)?;
        }
    }
    for p in paths
        .iter()
        .filter(|p| !index.contains_key(*p) && !ignore.matches(p))
    {
        if view != View::Status && (legacy || !head.contains_key(p)) {
            describe(&mut untracked, b'?', p)?;
        }
        if view != View::Overview {
            out.extend(b"?? ");
            quote_name(&mut out, p)?;
            out.push(b'\n');
        }
    }
    match view {
        View::Status => return Ok(out),
        View::Context => {
            if out.is_empty() {
                writeln!(out, "  (none)")?;
            }
        }
        View::Overview => {
            if let Some(branch) = tip.target().strip_prefix("refs/heads/") {
                writeln!(out, "Branch: {branch}")?;
            } else if let Some(id) = tip.id {
                writeln!(out, "HEAD: {id}")?;
            } else {
                writeln!(out, "HEAD: {}", tip.target())?;
            }
        }
    }
    // Mirror plan_save's selection rules without preparing a tree or writing objects.
    if cogit::workspace::git_merge_pending(repo)? {
        writeln!(out, "Save blocked: unfinished Git merge. Inspect 'git --git-dir=.cogit --work-tree=. status' at the repository root.")?;
        return Ok(out);
    }
    if repo
        .git_dir()
        .join(cogit::workspace::MERGE_STATE)
        .try_exists()?
    {
        writeln!(out, "Save blocked: unfinished merge. Inspect 'cogit ls-files -u' and review 'cogit merge --help'.")?;
        return Ok(out);
    }
    if repo
        .git_dir()
        .join(cogit::workspace::REPLAY_STATE)
        .try_exists()?
    {
        writeln!(out, "Save blocked: unfinished replay. Review 'cogit rebase --help' or 'cogit cherry-pick --help' for the operation you started.")?;
        return Ok(out);
    }
    if !head.is_empty() && !repo.git_dir().join("index").try_exists()? {
        writeln!(
            out,
            "Save blocked: missing index. Restore .cogit/index from a verified backup before making changes."
        )?;
        return Ok(out);
    }
    let mixed = legacy && index.values().any(|entry| entry.intent);
    if view == View::Overview {
        let title = if mixed {
            "Picked changes"
        } else if legacy {
            "Picked for save"
        } else {
            "Tracked changes"
        };
        for (label, changes) in [
            (title, &pending),
            ("Not picked", &remaining),
            ("Untracked", &untracked),
        ] {
            if !changes.is_empty() {
                writeln!(out, "\n{label}:")?;
                out.extend(changes);
            }
        }
    } else if legacy {
        writeln!(
            out,
            "  Left column: picked changes. Right: not picked. ?? means untracked."
        )?;
    }
    if mixed {
        writeln!(out, "Save blocked: picks and newly tracked paths cannot be mixed, even with a path argument.")?;
        writeln!(
            out,
            "Review 'cogit diff --cached' and 'cogit diff'. Back up picked versions first."
        )?;
        writeln!(out, "To keep working files instead, use 'cogit unpick <path>' on picks, then track new files again if needed.")?;
    } else if missing {
        writeln!(out, "Save blocked: a newly tracked file is missing. Recreate it or use 'cogit forget <path>'.")?;
    } else if pending.is_empty() {
        if !untracked.is_empty() {
            writeln!(
                out,
                "Next save: nothing tracked has changed. Untracked files stay on disk."
            )?;
            writeln!(
                out,
                "  cogit track <path>    Include a new file in the next save"
            )?;
        } else if tip.id.is_none() {
            writeln!(
                out,
                "No saves yet. Create a file, then run 'cogit track <path>'."
            )?;
        } else {
            writeln!(out, "Working tree clean.")?;
        }
    } else if legacy {
        writeln!(
            out,
            "\nNext save: picked versions only. Later edits and other unpicked changes remain in the working tree."
        )?;
        if !untracked.is_empty() {
            writeln!(out, "Untracked files stay on disk and out of the save.")?;
        }
        writeln!(out, "  cogit diff --cached   Review what will be saved")?;
        writeln!(out, "  cogit diff            Review edits that will remain")?;
        writeln!(
            out,
            "  cogit save \"message\"  Save all picks; path arguments are refused"
        )?;
        writeln!(
            out,
            "  cogit unpick <path>   Discard the picked version, not the working file"
        )?;
    } else {
        writeln!(
            out,
            "\nNext save: current tracked contents and removals across the repository."
        )?;
        if forgotten {
            writeln!(out, "Forgotten files leave the snapshot but stay on disk.")?;
        }
        if !untracked.is_empty() {
            writeln!(
                out,
                "Untracked files stay out. To include one, run 'cogit track <path>'."
            )?;
        }
        writeln!(out, "  cogit diff            Review tracked changes")?;
        writeln!(out, "  cogit save \"message\"  Save all tracked changes")?;
        writeln!(out, "  cogit save \"message\" <path>  Only that tracked file or directory; other changes remain pending")?;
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
