//! Changed-path filters describe the diff against the first parent only.
use crate::index::invalid;
use crate::object::store::ObjectStore;
use crate::object::tree::Mode;
use crate::object::{Object, ObjectId};
use crate::snapshot::MAX_DEPTH;
use std::collections::BTreeMap;
use std::io;

pub(super) const MAX_PATHS: usize = 512;

// MurmurHash3 x86_32. Git's v1 implementation sign-extended some non-ASCII
// bytes; we never use a negative for such keys and write a saturated filter.
fn murmur(key: &[u8], mut h: u32) -> u32 {
    let mix = |k: u32| {
        k.wrapping_mul(0xcc9e2d51)
            .rotate_left(15)
            .wrapping_mul(0x1b873593)
    };
    let (blocks, remainder) = key.as_chunks::<4>();
    for &block in blocks {
        h ^= mix(u32::from_le_bytes(block));
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xe6546b64);
    }
    let mut tail = [0; 4];
    tail[..remainder.len()].copy_from_slice(remainder);
    h ^= mix(u32::from_le_bytes(tail));
    h ^= key.len() as u32;
    h = (h ^ (h >> 16)).wrapping_mul(0x85ebca6b);
    h = (h ^ (h >> 13)).wrapping_mul(0xc2b2ae35);
    h ^ (h >> 16)
}

fn positions(key: &[u8], bytes: usize) -> impl Iterator<Item = usize> {
    let first = murmur(key, 0x293ae76f);
    let step = murmur(key, 0x7e646e2c);
    (0u32..7).map(move |i| first.wrapping_add(i.wrapping_mul(step)) as usize % (8 * bytes))
}

pub(super) fn maybe(filter: &[u8], path: &[u8]) -> bool {
    filter.is_empty()
        || !path.is_ascii()
        || positions(path, filter.len()).all(|bit| filter[bit / 8] & (1 << (bit % 8)) != 0)
}

pub(super) fn build(paths: &[Vec<u8>]) -> Vec<u8> {
    if paths.len() > MAX_PATHS || paths.iter().any(|key| !key.is_ascii()) {
        return vec![0xff];
    }
    let mut filter = vec![0; (paths.len() * 10).div_ceil(8).max(1)];
    for key in paths {
        for bit in positions(key, filter.len()) {
            filter[bit / 8] |= 1 << (bit % 8);
        }
    }
    filter
}

type Item = (Mode, ObjectId);

fn entries(store: &ObjectStore, tree: Option<ObjectId>) -> io::Result<BTreeMap<Vec<u8>, Item>> {
    let Some(tree) = tree else {
        return Ok(BTreeMap::new());
    };
    let Object::Tree(tree) = store.read(&tree)? else {
        return Err(invalid("expected tree in history"));
    };
    Ok(tree
        .entries()
        .iter()
        .map(|entry| (entry.name.clone(), (entry.mode, entry.id)))
        .collect())
}

/// A changed subtree ID is itself a changed directory prefix. Descend on
/// both sides of file/directory replacements; equal subtrees need no reads.
pub(super) fn changes(
    store: &ObjectStore,
    old: Option<ObjectId>,
    new: ObjectId,
) -> io::Result<Vec<Vec<u8>>> {
    let mut paths = Vec::new();
    let mut pending = vec![(old, Some(new), Vec::new(), 0)];
    while let Some((old, new, prefix, depth)) = pending.pop() {
        if old == new {
            continue;
        }
        if depth >= MAX_DEPTH {
            return Err(invalid("tree nesting limit exceeded"));
        }
        let mut before = entries(store, old)?;
        let after = entries(store, new)?;
        let mut record = |name: Vec<u8>, a: Option<Item>, b: Option<Item>| {
            if a == b || paths.len() > MAX_PATHS {
                return;
            }
            let mut path = prefix.clone();
            path.extend(name);
            paths.push(path.clone());
            let dir = |entry: Option<Item>| {
                entry
                    .filter(|(mode, _)| *mode == Mode::Directory)
                    .map(|(_, id)| id)
            };
            if dir(a).is_some() || dir(b).is_some() {
                path.push(b'/');
                pending.push((dir(a), dir(b), path, depth + 1));
            }
        };
        for (name, entry) in after {
            let previous = before.remove(&name);
            record(name, previous, Some(entry));
        }
        for (name, entry) in before {
            record(name, Some(entry), None);
        }
        if paths.len() > MAX_PATHS {
            break;
        }
    }
    Ok(paths)
}

pub(super) fn lookup(
    store: &ObjectStore,
    mut tree: ObjectId,
    path: &[u8],
) -> io::Result<Option<Item>> {
    let mut parts = path.split(|&b| b == b'/').peekable();
    while let Some(part) = parts.next() {
        let Object::Tree(value) = store.read(&tree)? else {
            return Err(invalid("expected tree in history"));
        };
        let Some(entry) = value.entries().iter().find(|e| e.name == part) else {
            return Ok(None);
        };
        if parts.peek().is_none() {
            return Ok(Some((entry.mode, entry.id)));
        }
        if entry.mode != Mode::Directory {
            return Ok(None);
        }
        tree = entry.id;
    }
    Ok(None)
}
