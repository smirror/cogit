//! A sparse directory is a physical abbreviation, never a logical file.
//! Expand in Git order so validation can reject overlaps instead of resolving
//! them by sorting or overwriting a map entry.
use super::*;
use crate::object::{store::ObjectStore, Object};
use crate::snapshot::{VerifiedTree, MAX_DEPTH};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

pub(super) const SPLIT_ERROR: &str = "split index and sparse index cannot be combined";

// A small DAG can name exponentially many files. Charge every occurrence,
// including repeated prefixes, before allocating its expanded record.
const MAX_EXPANDED: usize = 128 * 1024 * 1024;

fn charge(remaining: &mut usize, len: usize) -> io::Result<()> {
    *remaining = remaining
        .checked_sub(64 + len)
        .ok_or_else(|| invalid("expanded sparse entries exceed 128 MiB"))?;
    Ok(())
}

fn skipped(path: &[u8], mode: Mode, id: ObjectId) -> Record {
    let file = Tracked {
        mode,
        id,
        intent: false,
    };
    Record {
        skip: true,
        ..Record::new(path, file, 0)
    }
}

struct Expansion {
    files: Vec<Record>,
    remaining: usize,
    blobs: HashSet<ObjectId>,
    // Reuse only verified ranges from this load, never a cache-tree hint.
    seen: HashMap<ObjectId, (Range<usize>, usize)>,
}

impl Expansion {
    fn tree(
        &mut self,
        store: &ObjectStore,
        id: ObjectId,
        path: &mut Vec<u8>,
        depth: usize,
    ) -> io::Result<()> {
        if depth >= MAX_DEPTH {
            return Err(invalid("tree nesting limit exceeded"));
        }
        let start = self.files.len();
        let prefix = path.len();
        if let Some((range, offset)) = self.seen.get(&id) {
            for i in range.clone() {
                let old = &self.files[i];
                let suffix = &old.path[*offset..];
                if depth + suffix.iter().filter(|&&c| c == b'/').count() >= MAX_DEPTH {
                    return Err(invalid("tree nesting limit exceeded"));
                }
                charge(&mut self.remaining, prefix + suffix.len())?;
                path.extend_from_slice(suffix);
                self.files.push(skipped(path, old.file.mode, old.file.id));
                path.truncate(prefix);
            }
            return Ok(());
        }
        let Object::Tree(tree) = store.read(&id)? else {
            return Err(invalid("expected sparse directory tree"));
        };
        if tree.entries().is_empty() {
            return Err(invalid("empty tree in sparse directory"));
        }
        for entry in tree.entries() {
            if prefix + entry.name.len() > self.remaining {
                return Err(invalid("expanded sparse entries exceed 128 MiB"));
            }
            path.extend_from_slice(&entry.name);
            if entry.mode == Mode::Directory {
                path.push(b'/');
                self.tree(store, entry.id, path, depth + 1)?;
            } else {
                charge(&mut self.remaining, path.len())?;
                if self.blobs.insert(entry.id) {
                    store.read_blob(&entry.id)?;
                }
                self.files.push(skipped(path, entry.mode, entry.id));
            }
            path.truncate(prefix);
        }
        self.seen.insert(id, (start..self.files.len(), prefix));
        Ok(())
    }
}

pub(super) fn expand(
    repo: &Repository,
    records: Vec<Record>,
) -> io::Result<(Vec<Record>, Vec<Record>)> {
    for pair in records.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if a.path > b.path || (a.file.mode == Mode::Directory && b.path.starts_with(&a.path)) {
            return Err(invalid("unordered or overlapping sparse index entries"));
        }
    }
    let mut expanded = Expansion {
        files: Vec::new(),
        remaining: MAX_EXPANDED,
        blobs: HashSet::new(),
        seen: HashMap::new(),
    };
    let store = repo.objects();
    let mut dirs = Vec::new();
    for mut r in records {
        if r.file.mode != Mode::Directory {
            expanded.files.push(r);
            continue;
        }
        if !r.skip || r.stage != 0 || r.file.intent || r.file.id.is_zero() {
            return Err(invalid("invalid sparse directory flags, stage or ID"));
        }
        validate_path(
            r.path
                .strip_suffix(b"/")
                .ok_or_else(|| invalid("missing sparse directory slash"))?,
        )?;
        let depth = r.path.iter().filter(|&&c| c == b'/').count();
        expanded.tree(&store, r.file.id, &mut r.path, depth)?;
        dirs.push(r);
    }
    Ok((expanded.files, dirs))
}

/// Only called after matching all logical entries against the saved tree.
/// A skipped file at the root or in a partially selected directory stays flat.
pub(super) fn collapse(records: &[Record], tree: &VerifiedTree) -> io::Result<Vec<Record>> {
    fn visit(
        mut rest: &[Record],
        offset: usize,
        tree: &VerifiedTree,
        dirs: &mut Vec<Record>,
        remaining: &mut usize,
    ) -> io::Result<()> {
        while let Some(first) = rest.first() {
            let Some(slash) = first.path[offset..].iter().position(|&c| c == b'/') else {
                rest = &rest[1..];
                continue;
            };
            let prefix = &first.path[..offset + slash + 1];
            let n = rest.partition_point(|r| r.path.starts_with(prefix));
            let (group, tail) = rest.split_at(n);
            if group.iter().all(|r| r.skip) {
                for r in group {
                    charge(remaining, r.path.len())?;
                }
                dirs.push(skipped(
                    prefix,
                    Mode::Directory,
                    tree.sparse_directory(prefix)?,
                ));
            } else if group.iter().any(|r| r.skip) {
                visit(group, prefix.len(), tree, dirs, remaining)?;
            }
            rest = tail;
        }
        Ok(())
    }
    let mut remaining = MAX_EXPANDED;
    let mut dirs = Vec::new();
    visit(records, 0, tree, &mut dirs, &mut remaining)?;
    Ok(dirs)
}

/// Ordinary writes cannot change or delete a skipped file. A new visible
/// sibling, however, means we must emit that directory's individual files.
pub(super) fn fold(mut records: &[Record], dirs: &[Record]) -> Vec<Record> {
    let mut out = Vec::new();
    for dir in dirs {
        let before = records.partition_point(|r| r.path < dir.path);
        out.extend_from_slice(&records[..before]);
        records = &records[before..];
        let n = records.partition_point(|r| r.path.starts_with(&dir.path));
        if n != 0 && records[..n].iter().all(|r| r.skip) {
            out.push(dir.clone());
        } else {
            out.extend_from_slice(&records[..n]);
        }
        records = &records[n..];
    }
    out.extend_from_slice(records);
    out
}

#[test]
fn repeated_tree_checks_depth_at_each_prefix_and_keeps_raw_names() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, _) = Repository::init(dir.path()).unwrap();
    let file = Tracked {
        mode: Mode::Executable,
        id: repo
            .objects()
            .write_blob(&crate::object::blob::Blob::new(vec![42]))
            .unwrap(),
        intent: false,
    };
    let files = Snapshot::from([(b"inner/\xff".to_vec(), file)]);
    let tree = crate::snapshot::write_tree(&repo, &files).unwrap();
    let load = |depth| {
        let records = [
            skipped(b"a/", Mode::Directory, tree),
            skipped(&b"z/".repeat(depth), Mode::Directory, tree),
        ];
        let bytes = encode_records(repo.hash_kind(), &records, &[(b"sdir", &[])], 4).unwrap();
        Loaded::from_bytes(&repo, &bytes, None, false)
    };
    let state = load(MAX_DEPTH - 2).unwrap();
    assert_eq!(state.records.len(), 2);
    assert!(state
        .records
        .iter()
        .all(|r| r.skip && r.file == file && r.path.ends_with(b"inner/\xff")));
    assert!(load(MAX_DEPTH - 1).is_err());
}

#[test]
fn marker_only_is_a_layout_not_a_standalone_snapshot_or_split_base() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, _) = Repository::init(dir.path()).unwrap();
    let bytes = encode_records(repo.hash_kind(), &[], &[(b"sdir", &[])], 2).unwrap();
    let state = Loaded::from_bytes(&repo, &bytes, None, false).unwrap();
    assert_eq!(state.serialise(&repo).unwrap(), bytes);
    assert!(decode(&bytes).is_err());
    assert!(Loaded::from_bytes(&repo, &bytes, None, true).is_err());
}
