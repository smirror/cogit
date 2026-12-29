//! Merge two scripts in the coordinates of their common input.
use cogit::delta_diff::{edits, is_text, lines, Algorithm};
use cogit::index::{Snapshot, Stages, Tracked};
use cogit::object::blob::Blob;
use cogit::repository::Repository;
use std::{collections::BTreeSet, io};

fn text(base: &[u8], ours: &[u8], theirs: &[u8]) -> Option<Vec<u8>> {
    if ![base, ours, theirs].into_iter().all(is_text) {
        return None;
    }
    let base = lines(base);
    let mut changes = Vec::new();
    for side in [lines(ours), lines(theirs)] {
        for edit in edits(&base, &side, Algorithm::Myers) {
            changes.push((edit.old, side[edit.new].to_vec()));
        }
    }
    changes.sort_by_key(|(range, _)| (range.start, range.end));
    changes.dedup();
    let mut cursor = 0;
    let mut out = Vec::new();
    for (i, (range, replacement)) in changes.into_iter().enumerate() {
        // No unchanged line between edits: don't guess insertion order, even
        // when the half-open ranges merely touch. Identical edits ran once.
        if i != 0 && range.start <= cursor {
            return None;
        }
        out.extend_from_slice(&base[cursor..range.start]);
        out.extend(replacement);
        cursor = range.end;
    }
    out.extend_from_slice(&base[cursor..]);
    Some(out.concat())
}

pub(super) fn combine(
    repo: &Repository,
    b: Tracked,
    o: Tracked,
    t: Tracked,
) -> io::Result<Option<Tracked>> {
    // Regular files only: the executable bit has just two possible values.
    let mode = if b.mode == o.mode { t.mode } else { o.mode };
    let id = if o.id == t.id || t.id == b.id {
        o.id
    } else if o.id == b.id {
        t.id
    } else {
        let store = repo.objects();
        let read = |f: Tracked| store.read_blob(&f.id);
        let Some(bytes) = text(read(b)?.content(), read(o)?.content(), read(t)?.content()) else {
            return Ok(None);
        };
        store.write_blob(&Blob::new(bytes))?
    };
    Ok(Some(Tracked {
        mode,
        id,
        intent: false,
    }))
}

// Replay deliberately applies a patch at its original paths.
pub(crate) fn combine_lines(
    repo: &Repository,
    base: &Snapshot,
    ours: &Snapshot,
    theirs: &Snapshot,
) -> io::Result<Stages> {
    let paths = base
        .keys()
        .chain(ours.keys())
        .chain(theirs.keys())
        .collect::<BTreeSet<_>>();
    combine_paths(repo, base, ours, theirs, paths)
}

pub(super) fn combine_paths<'a>(
    repo: &Repository,
    base: &Snapshot,
    ours: &Snapshot,
    theirs: &Snapshot,
    paths: impl IntoIterator<Item = &'a Vec<u8>>,
) -> io::Result<Stages> {
    let mut result = Stages::new();
    for path in paths {
        let [b, o, t] = [base, ours, theirs].map(|files| files.get(path).copied());
        let clean = if o == t || b == t {
            Some(o)
        } else if b == o {
            Some(t)
        } else if let (Some(b), Some(o), Some(t)) = (b, o, t) {
            combine(repo, b, o, t)?.map(Some)
        } else {
            None
        };
        match clean {
            Some(Some(file)) => {
                result.insert((path.clone(), 0), file);
            }
            Some(None) => (), // A clean deletion.
            None => {
                for (stage, entry) in [(1, b), (2, o), (3, t)] {
                    if let Some(file) = entry {
                        result.insert((path.clone(), stage), file);
                    }
                }
            }
        }
    }
    Ok(result)
}
