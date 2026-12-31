//! Merge two scripts in the coordinates of their common input.
use cogit::delta_diff::{bounded_myers, is_text, lines};
use cogit::index::{Snapshot, Stages, Tracked};
use cogit::object::blob::Blob;
use cogit::repository::Repository;
use std::{collections::BTreeSet, io};

const ANCHOR_BUDGET: usize = 4_000_000;

// A separator must match the same line in every shortest script. Start
// with one Myers alignment, then find which of its matches can be bypassed.
fn anchors(base: &[&[u8]], side: &[&[u8]], remaining: &mut usize) -> Option<Vec<Option<usize>>> {
    let edits = bounded_myers(base, side, remaining)?;
    let mut matches = Vec::with_capacity(base.len());
    let mut new = 0;
    let mut deleted = 0;
    for edit in edits {
        matches.extend((new..edit.new.start).map(Some));
        matches.resize(edit.old.end, None);
        deleted += edit.old.len();
        new = edit.new.end;
    }
    matches.extend((new..side.len()).map(Some));
    if deleted == base.len() {
        return Some(matches);
    }
    let inserted = side.len() - (base.len() - deleted);

    // For each prefix pair minimize (edit distance, end of last Myers
    // match used). Only diagonals reachable with this many deletions and
    // insertions matter. In row i, column j has slot k = j + deleted - i.
    // Charge the whole band before allocating or visiting any cells. Even
    // a trivial append can leave a very wide band after a cheap Myers pass.
    let columns = |i: usize| i.saturating_sub(deleted)..side.len().min(i + inserted) + 1;
    for i in 0..=base.len() {
        *remaining = remaining.checked_sub(columns(i).len())?;
    }
    let width = deleted + inserted;
    let mut row = vec![(0, 0); width + 1];
    let mut bypass = vec![0; base.len() + 1];
    for (i, skipped) in bypass.iter_mut().enumerate() {
        for j in columns(i) {
            let k = j + deleted - i;
            let mut best = (i + j, 0);
            if i > 0 && k < width {
                let (cost, last) = row[k + 1];
                best = best.min((cost + 1, last));
            }
            if j > 0 && k > 0 {
                let (cost, last) = row[k - 1];
                best = best.min((cost + 1, last));
            }
            if i > 0 && j > 0 && base[i - 1] == side[j - 1] {
                let (cost, last) = row[k];
                let canonical = matches[i - 1] == Some(j - 1);
                best = best.min((cost, if canonical { i } else { last }));
            }
            row[k] = best;
        }
        // Any shortest prefix reaching a Myers match can continue
        // along Myers to the end, skipping every match in last..i.
        if let Some(j) = matches.get(i).copied().unwrap_or(Some(side.len())) {
            *skipped = row[j + deleted - i].1;
        }
    }
    // Union the skipped intervals in one backwards pass.
    let mut start = bypass[base.len()];
    for i in (0..base.len()).rev() {
        if matches[i].is_some() {
            if start <= i {
                matches[i] = None;
            }
            start = start.min(bypass[i]);
        }
    }
    Some(matches)
}

fn text(base: &[u8], ours: &[u8], theirs: &[u8]) -> Option<Vec<u8>> {
    if ![base, ours, theirs].into_iter().all(is_text) {
        return None;
    }
    let [base, ours, theirs] = [base, ours, theirs].map(lines);
    let mut remaining = ANCHOR_BUDGET;
    let left = anchors(&base, &ours, &mut remaining)?;
    let right = anchors(&base, &theirs, &mut remaining)?;
    let mut out = Vec::new();
    let (mut b, mut o, mut t) = (0, 0, 0);
    // Between shared anchors, accept only one-sided or identical edits.
    let separators = left
        .into_iter()
        .zip(right)
        .enumerate()
        .filter_map(|(i, (j, k))| Some((i, j?, k?)))
        .chain([(base.len(), ours.len(), theirs.len())]);
    for (i, j, k) in separators {
        let (before, left, right) = (&base[b..i], &ours[o..j], &theirs[t..k]);
        if left == right || right == before {
            out.extend_from_slice(left);
        } else if left == before {
            out.extend_from_slice(right);
        } else {
            return None;
        }
        if i < base.len() {
            out.push(base[i]);
        }
        (b, o, t) = (i + 1, j + 1, k + 1);
    }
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

#[test]
fn anchors_match_all_longest_subsequences() {
    // Brute-force all subsequences. A pair is mandatory iff forbidding
    // that pair reduces the longest common subsequence length.
    fn longest(a: &[&[u8]], b: &[&[u8]], forbidden: (usize, usize)) -> usize {
        let (Some((x, xs)), Some((y, ys))) = (a.split_last(), b.split_last()) else {
            return 0;
        };
        let skip = longest(xs, b, forbidden).max(longest(a, ys, forbidden));
        if x == y && (xs.len(), ys.len()) != forbidden {
            skip.max(1 + longest(xs, ys, forbidden))
        } else {
            skip
        }
    }

    // The high bit marks the length; the lower bits encode the lines.
    let alphabet = [b"a".as_slice(), b"b".as_slice()];
    let words: Vec<Vec<_>> = (1..32usize)
        .map(|bits| {
            (0..bits.ilog2())
                .map(|i| alphabet[(bits >> i) & 1])
                .collect()
        })
        .collect();
    for base in &words {
        for side in &words {
            let length = longest(base, side, (base.len(), side.len()));
            let expected: Vec<_> = (0..base.len())
                .map(|i| (0..side.len()).find(|&j| longest(base, side, (i, j)) < length))
                .collect();
            let mut remaining = ANCHOR_BUDGET;
            assert_eq!(
                anchors(base, side, &mut remaining).unwrap(),
                expected,
                "{base:?} / {side:?}"
            );
        }
    }
}
