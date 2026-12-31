//! A closed list, not a search for files that happen to look like object IDs.
use super::{invalid, Repository};
use rustix::fs::{open, Mode, OFlags};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;

pub(super) type Inventory = BTreeMap<String, Stamp>;

#[derive(Eq, PartialEq)]
pub(super) struct Stamp {
    pub directory: bool,
    pub size: u64,
    dev: u64,
    ino: u64,
    mode: u32,
    changed: (i64, i64),
    // A private, transient comparison stamp, not an on-disk object ID.
    hash: [u8; 32],
}

fn hex(name: &str, n: usize) -> bool {
    name.len() == n
        && name
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn supported(path: &str, dir: bool, width: usize) -> bool {
    if path.ends_with(".lock") {
        return false;
    }
    if path.starts_with("refs/") || path.starts_with("logs/refs/") {
        return crate::refs::validate(path.strip_prefix("logs/").unwrap_or(path)).is_ok();
    }
    // Git installs executable samples here. Inventory but never execute or
    // publish hook contents; links and special files still fail Stamp::read.
    if let Some(name) = path.strip_prefix("hooks/") {
        return !dir && !name.contains('/');
    }
    if dir {
        return matches!(
            path,
            "hooks"
                | "branches"
                | "info"
                | "logs"
                | "logs/refs"
                | "refs"
                | "objects"
                | "objects/info"
                | "objects/pack"
                | "objects/info/commit-graphs"
        ) || path.strip_prefix("objects/").is_some_and(|s| hex(s, 2));
    }
    if let Some(name) = path.strip_prefix("objects/info/commit-graphs/") {
        return name == "commit-graph-chain" || layer_id(path, width).is_some();
    }
    if path == "objects/pack/multi-pack-index" {
        return true;
    }
    if let Some(rest) = path.strip_prefix("objects/pack/pack-") {
        return matches!(rest.split_once('.'), Some((id, "idx" | "pack")) if hex(id, width));
    }
    if let Some((a, b)) = path
        .strip_prefix("objects/")
        .and_then(|s| s.split_once('/'))
    {
        return path == "objects/info/commit-graph" || (hex(a, 2) && hex(b, width - 2));
    }
    if let Some(digest) = path.strip_prefix("commit-graph-damaged-") {
        return hex(digest, 64);
    }
    matches!(
        path,
        "HEAD"
            | "ORIG_HEAD"
            | "FETCH_HEAD"
            | "description"
            | "COMMIT_EDITMSG"
            | "config"
            | "info/exclude"
            | "packed-refs"
            | "logs/HEAD"
            | "index"
            | "operations"
            | "commit-graph.checksum"
            | "index-stat.checksum"
    ) || ["operation-", "sharedindex."]
        .iter()
        .any(|p| path.strip_prefix(p).is_some_and(|s| hex(s, width)))
}

pub(super) fn layer_id(path: &str, width: usize) -> Option<&str> {
    let id = path
        .strip_prefix("objects/info/commit-graphs/graph-")?
        .strip_suffix(".graph")?;
    hex(id, width).then_some(id)
}

pub(super) fn changed() -> io::Error {
    invalid("repository changed during GC; preserve both copies and inspect before retrying")
}

impl Stamp {
    pub fn matches(&self, meta: &Metadata) -> bool {
        self.dev == meta.dev()
            && self.ino == meta.ino()
            && self.mode == meta.mode()
            && (self.directory
                || (self.size == meta.len()
                    && self.changed == (meta.ctime(), meta.ctime_nsec())
                    && meta.nlink() == 1))
    }

    pub fn open(&self, path: &Path) -> io::Result<File> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = File::from(open(path, flags, Mode::empty())?);
        if !self.matches(&file.metadata()?) {
            return Err(changed());
        }
        Ok(file)
    }

    fn read(path: &Path, name: &str, meta: &Metadata, width: usize) -> io::Result<Self> {
        let mut stamp = Self {
            directory: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            dev: meta.dev(),
            ino: meta.ino(),
            mode: meta.mode(),
            changed: (0, 0),
            hash: [0; 32],
        };
        if !stamp.directory {
            if !meta.is_file() || meta.nlink() != 1 || meta.len() > 256 * 1024 * 1024 {
                return Err(invalid(format!(
                    "unsafe or oversized GC input: {}",
                    path.display()
                )));
            }
            stamp.changed = (meta.ctime(), meta.ctime_nsec());
            let file = stamp.open(path)?;
            if name.starts_with("objects/pack/") && name.ends_with(".pack") {
                let mut trailer = vec![0; width];
                file.read_exact_at(&mut trailer, meta.len().saturating_sub(width as u64))?;
                if !path.ends_with(format!("pack-{}.pack", hex::encode(trailer))) {
                    return Err(invalid("pack name does not match its checksum"));
                }
            }
            let mut hash = Sha256::new();
            let mut input = (&file).take(meta.len() + 1);
            let mut buf = [0; 32768];
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
            }
            if input.limit() != 1 || !stamp.matches(&file.metadata()?) {
                return Err(changed());
            }
            stamp.hash = hash.finalize().into();
            if name
                .strip_prefix("commit-graph-damaged-")
                .is_some_and(|digest| digest != hex::encode(stamp.hash))
            {
                return Err(invalid("damaged graph backup checksum mismatch"));
            }
        }
        Ok(stamp)
    }
}

pub(super) fn inventory(repo: &Repository, skip: Option<&Path>) -> io::Result<Inventory> {
    inventory_except(repo, |path| Some(path) == skip)
}

pub(super) fn inventory_except(
    repo: &Repository,
    skip: impl Fn(&Path) -> bool,
) -> io::Result<Inventory> {
    let mut files = Inventory::new();
    let tables = if repo.reftable()? {
        Some(crate::refs::reftable::manifest(repo)?)
    } else {
        None
    };
    let mut pending = vec![repo.git_dir().to_owned()];
    while let Some(dir) = pending.pop() {
        if !fs::symlink_metadata(&dir)?.is_dir() {
            return Err(changed());
        }
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if skip(&path) {
                continue;
            }
            let name = path
                .strip_prefix(repo.git_dir())
                .unwrap()
                .to_str()
                .ok_or_else(|| invalid("non-UTF8 GC input"))?;
            let meta = fs::symlink_metadata(&path)?;
            let allowed = match (tables.as_ref(), name) {
                (Some(_), "reftable") => meta.is_dir(),
                (Some(_), "reftable/tables.list" | "refs/heads") => meta.is_file(),
                (Some(names), path) if path.starts_with("reftable/") => {
                    meta.is_file() && names.contains(&path["reftable/".len()..])
                }
                (Some(_), "ORIG_HEAD") => false, // table key, never a second loose copy
                (Some(_), path)
                    if path == "packed-refs" || path == "logs" || path.starts_with("refs/") =>
                {
                    false
                }
                _ => supported(name, meta.is_dir(), repo.hash_kind().hex_len()),
            };
            if !allowed {
                return Err(invalid(format!(
                    "busy or unsupported repository state: {name:?}"
                )));
            }
            files.insert(
                name.to_owned(),
                Stamp::read(&path, name, &meta, repo.hash_kind().len())?,
            );
            if meta.is_dir() {
                pending.push(path);
            }
        }
    }
    if let Some(names) = tables {
        if names
            .iter()
            .any(|name| !files.contains_key(&format!("reftable/{name}")))
        {
            return Err(changed());
        }
    }
    Ok(files)
}

pub(super) fn bytes(files: &Inventory) -> u64 {
    files
        .iter()
        .filter(|(name, _)| name.starts_with("objects/") && !name.starts_with("objects/info/"))
        .map(|(_, stamp)| stamp.size)
        .sum()
}
