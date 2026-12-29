use super::is_text;
use crate::index::{Snapshot, Tracked};
use crate::object::blob::Blob;
use crate::object::ObjectId;
use std::collections::{BTreeMap, HashMap};
use std::io;

#[derive(Debug, Eq, PartialEq)]
pub struct Rename<'a> {
    pub from: &'a [u8],
    pub to: &'a [u8],
    pub percent: u8,
}

fn missing<'a>(a: &'a Snapshot, b: &Snapshot) -> BTreeMap<ObjectId, Vec<&'a [u8]>> {
    let mut groups = BTreeMap::<_, Vec<&[u8]>>::new();
    for (path, entry) in a {
        if !b.contains_key(path) {
            groups.entry(entry.id).or_default().push(path);
        }
    }
    groups
}

/// Match removed to added paths only. Ambiguous exact groups are reserved,
/// never broken by iteration order or reconsidered as weaker matches. The
/// loader is called only for inexact candidates, at most once per path.
pub fn renames<'a>(
    old: &'a Snapshot,
    new: &'a Snapshot,
    read: impl FnMut(&[u8], &Tracked) -> io::Result<Blob>,
) -> io::Result<Vec<Rename<'a>>> {
    detect(old, new, read, None)
}

/// History must distinguish a new path from a skipped similarity search.
/// Exact groups need no scoring; otherwise account for repeated signature scans.
pub fn rename_source<'a>(
    old: &'a Snapshot,
    new: &'a Snapshot,
    path: &[u8],
    remaining: &mut usize,
    read: impl FnMut(&[u8], &Tracked) -> io::Result<Blob>,
) -> io::Result<Option<&'a [u8]>> {
    Ok(detect(old, new, read, Some((path, remaining)))?
        .into_iter()
        .find(|pair| pair.to == path)
        .map(|pair| pair.from))
}

fn detect<'a>(
    old: &'a Snapshot,
    new: &'a Snapshot,
    mut read: impl FnMut(&[u8], &Tracked) -> io::Result<Blob>,
    mut history: Option<(&[u8], &mut usize)>,
) -> io::Result<Vec<Rename<'a>>> {
    let mut removed = missing(old, new);
    let mut added = missing(new, old);
    let mut found = Vec::new();
    removed.retain(|id, sources| {
        let Some(targets) = added.remove(id) else {
            return true;
        };
        if let ([from], [to]) = (sources.as_slice(), targets.as_slice()) {
            found.push(Rename {
                from,
                to,
                percent: 100,
            });
        }
        false
    });
    let sources: Vec<_> = removed.into_values().flatten().collect();
    let targets: Vec<_> = added.into_values().flatten().collect();
    // Bound quadratic work without weakening exact detection.
    if sources.is_empty()
        || targets.is_empty()
        || history
            .as_ref()
            .is_some_and(|(path, _)| !targets.contains(path))
    {
        return Ok(found);
    }
    if sources.len().saturating_mul(targets.len()) > 10_000 {
        if history.is_some() {
            return Err(io::Error::other("rename candidate limit exceeded"));
        }
        return Ok(found);
    }
    let mut right = Vec::new();
    for &to in &targets {
        right.push(Signature::new(&read(to, &new[to])?));
    }
    let mut outgoing = vec![Best::default(); sources.len()];
    let mut incoming = vec![Best::default(); targets.len()];
    for (i, &from) in sources.iter().enumerate() {
        let Some(left) = Signature::new(&read(from, &old[from])?) else {
            continue;
        };
        if let Some((_, remaining)) = &mut history {
            **remaining = remaining
                .checked_sub(left.size.saturating_mul(targets.len()))
                .ok_or_else(|| io::Error::other("rename comparison limit exceeded"))?;
        }
        for (j, target) in right.iter().enumerate() {
            let Some(target) = target else { continue };
            let score = left.similarity(target);
            if score >= 50 {
                outgoing[i].consider(j, score);
                incoming[j].consider(i, score);
            }
        }
    }
    for (i, best) in outgoing.iter().enumerate() {
        if let Some(j) = best.index {
            if incoming[j].index == Some(i) {
                found.push(Rename {
                    from: sources[i],
                    to: targets[j],
                    percent: best.score,
                });
            }
        }
    }
    Ok(found)
}

#[derive(Clone, Default)]
struct Best {
    index: Option<usize>,
    score: u8,
}

impl Best {
    fn consider(&mut self, index: usize, score: u8) {
        if score > self.score {
            self.index = Some(index);
            self.score = score;
        } else if score == self.score {
            self.index = None;
        }
    }
}

/// Multiset of full text lines weighted by bytes, not by number of lines.
struct Signature {
    size: usize,
    bytes: HashMap<Vec<u8>, usize>,
}

impl Signature {
    fn new(blob: &Blob) -> Option<Self> {
        let data = blob.content();
        if data.is_empty() || !is_text(data) {
            return None;
        }
        let mut bytes = HashMap::new();
        for line in data.split_inclusive(|&b| b == b'\n') {
            *bytes.entry(line.to_vec()).or_default() += line.len();
        }
        Some(Self {
            size: data.len(),
            bytes,
        })
    }

    fn similarity(&self, other: &Self) -> u8 {
        let total = self.size.max(other.size);
        if self.size.min(other.size) < total.div_ceil(2) {
            return 0;
        }
        let common: usize = self
            .bytes
            .iter()
            .map(|(line, &n)| n.min(*other.bytes.get(line).unwrap_or(&0)))
            .sum();
        // A rearrangement can share every line; reserve 100 for equal IDs.
        (100 * common as u64 / total as u64).min(99) as u8
    }
}
