//! Match each side against the base independently. A move consumes both
//! names: neither the deletion nor the addition is a separate merge input.
use super::lines;
use cogit::delta_diff;
use cogit::index::{self, Snapshot, Stages};
use cogit::object::blob::Blob;
use cogit::repository::Repository;
use std::{collections::BTreeMap, io};

/// Merge snapshots without consulting HEAD, the index or the working tree.
/// Only clean content merges may need to store new blobs.
pub fn merge_snapshots(
    repo: &Repository,
    base: &Snapshot,
    ours: &Snapshot,
    theirs: &Snapshot,
) -> io::Result<Stages> {
    let store = repo.objects();
    let empty = Blob::new(Vec::new()).object_id_for(repo.hash_kind());
    let mut moves = BTreeMap::<_, [Option<&[u8]>; 2]>::new();
    for (i, side) in [ours, theirs].into_iter().enumerate() {
        for change in delta_diff::renames(base, side, |_, f| store.read_blob(&f.id))? {
            // An empty blob gives no evidence of identity. Keep the deletion
            // and addition independent so edits conflict at the original name.
            if base[change.from].id == empty {
                continue;
            }
            moves.entry(change.from).or_default()[i] = Some(change.to);
        }
    }

    // Preflight the union of possible output names, including all conflict
    // stages, before writing even a merged blob. A one-sided name survives
    // unless it was unchanged on that side and deleted on the other.
    let mut paths = Snapshot::new();
    for (side, opposite) in [(ours, theirs), (theirs, ours)] {
        for (path, file) in side {
            if !moves.contains_key(path.as_slice())
                && (base.get(path) != Some(file) || opposite.contains_key(path))
            {
                paths.insert(path.clone(), *file);
            }
        }
    }
    for (&from, &[left, right]) in &moves {
        if matches!((left, right), (Some(l), Some(r)) if l != r) {
            paths.insert(from.to_vec(), base[from]);
        }
        for (dest, other, opposite) in [(left, right, theirs), (right, left, ours)] {
            let Some(to) = dest else { continue };
            // An independent addition or a move from another source must
            // never be overwritten, even when the blobs happen to match.
            if other != dest && opposite.contains_key(to) {
                return Err(io::Error::other(format!(
                    "merge conflict: rename destination {:?} already in use",
                    String::from_utf8_lossy(to)
                )));
            }
        }
    }

    index::validate(&paths)?;

    for (&from, destinations) in &moves {
        paths.remove(from);
        for &dest in destinations.iter().flatten() {
            paths.remove(dest);
        }
    }
    let mut stages = lines::combine_paths(repo, base, ours, theirs, paths.keys())?;
    for (from, [left, right]) in moves {
        let b = base[from];
        let o = ours.get(left.unwrap_or(from)).copied();
        let t = theirs.get(right.unwrap_or(from)).copied();
        let to = left.or(right).unwrap();
        if let (Some(o), Some(t)) = (o, t) {
            let merged = lines::combine(repo, b, o, t)?;
            if let (Some(l), Some(r)) = (left, right) {
                if l != r {
                    // A clean content merge still cannot choose a name. If
                    // edits overlap, retain both inputs rather than markers.
                    stages.insert((from.to_vec(), 1), b);
                    stages.insert((l.to_vec(), 2), merged.unwrap_or(o));
                    stages.insert((r.to_vec(), 3), merged.unwrap_or(t));
                    continue;
                }
            }
            if let Some(file) = merged {
                stages.insert((to.to_vec(), 0), file);
                continue;
            }
        }
        // Rename/delete conflicts even when the move changed no bytes.
        for (stage, file) in [(1, Some(b)), (2, o), (3, t)] {
            if let Some(file) = file {
                stages.insert((to.to_vec(), stage), file);
            }
        }
    }
    Ok(stages)
}
