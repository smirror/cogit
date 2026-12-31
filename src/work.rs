//! Paths stay as repository-relative bytes. Walk using directory descriptors so
//! no intermediate symlink can redirect a read or a destructive operation.
use crate::index::{invalid, validate_path, Snapshot, Tracked};
use crate::object::blob::Blob;
use crate::object::store::MAX_OBJECT_SIZE;
use crate::object::tree::Mode;
use crate::repository::Repository;
use crate::snapshot::MAX_DEPTH;
use rustix::fs::{self as at, AtFlags, Dir, FileType, OFlags};
use rustix::io::Errno;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
use std::path::{Component, Path};

const READ: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK);

pub fn relative(repo: &Repository, input: &Path) -> io::Result<Vec<u8>> {
    if input.as_os_str().is_empty() {
        return Err(invalid("empty path"));
    }
    let cwd = std::env::current_dir()?;
    let mut path = cwd
        .strip_prefix(repo.work_tree())
        .map_err(|_| invalid("outside repository"))?
        .to_owned();
    for part in input.components() {
        match part {
            Component::CurDir => (),
            Component::Normal(name) => path.push(name),
            _ => return Err(invalid("use a relative path without '..'")),
        }
    }
    let bytes = path.as_os_str().as_bytes();
    if !bytes.is_empty() {
        validate_path(bytes)?;
    }
    Ok(bytes.to_vec())
}

pub fn within(path: &[u8], prefix: &[u8]) -> bool {
    prefix.is_empty()
        || path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.starts_with(b"/"))
}

fn root(repo: &Repository) -> io::Result<File> {
    Ok(at::open(
        repo.work_tree(),
        READ | OFlags::DIRECTORY,
        at::Mode::empty(),
    )?
    .into())
}

// Tree/index codecs may carry names that the worktree cannot represent.
// Check the entire suffix before we can return ENOENT or create any directory.
pub(crate) fn validate_target(path: &[u8]) -> io::Result<()> {
    validate_path(path)?;
    for (depth, part) in path.split(|&b| b == b'/').enumerate() {
        if part.len() > 255 {
            return Err(Errno::NAMETOOLONG.into());
        }
        if depth >= MAX_DEPTH {
            return Err(invalid("worktree nesting limit exceeded"));
        }
        #[cfg(target_os = "macos")]
        if std::str::from_utf8(part).is_err() {
            return Err(invalid("worktree filenames must be UTF-8 on macOS"));
        }
    }
    Ok(())
}

fn parent<'a>(repo: &Repository, path: &'a [u8], create: bool) -> io::Result<(File, &'a [u8])> {
    validate_target(path)?;
    let mut dir = root(repo)?;
    let mut parts = path.split(|&c| c == b'/');
    let name = parts.next_back().unwrap();
    while let Some(part) = parts.next() {
        let open = || at::openat(&dir, part, READ | OFlags::DIRECTORY, at::Mode::empty());
        dir = match open() {
            Err(Errno::NOENT) if !create => {
                // Probe the remaining names on the destination filesystem, not
                // just against the portable limit. Never follow or open a link.
                for component in parts.chain(std::iter::once(name)) {
                    match at::statat(&dir, component, AtFlags::SYMLINK_NOFOLLOW) {
                        Ok(_) | Err(Errno::NOENT) => (),
                        Err(e) => return Err(e.into()),
                    }
                }
                return Err(Errno::NOENT.into());
            }
            Err(Errno::NOENT) if create => {
                at::mkdirat(&dir, part, at::Mode::from_raw_mode(0o777))?;
                open()?
            }
            other => other?,
        }
        .into();
    }
    Ok((dir, name))
}

fn read_at(repo: &Repository, dir: &File, name: &[u8]) -> io::Result<(Tracked, Blob)> {
    let file = File::from(at::openat(dir, name, READ, at::Mode::empty())?);
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(invalid("expected a regular file"));
    }
    let mode = if meta.permissions().mode() & 0o100 != 0 {
        Mode::Executable
    } else {
        Mode::File
    };
    let mut bytes = Vec::new();
    file.take(MAX_OBJECT_SIZE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_OBJECT_SIZE {
        return Err(invalid("worktree file exceeds 128 MiB"));
    }
    let blob = Blob::new(bytes);
    Ok((
        Tracked {
            mode,
            intent: false,
            id: blob.object_id_for(repo.hash_kind()),
        },
        blob,
    ))
}

/// Register only the name and mode. Do not read the file or store its contents.
pub fn intent(
    repo: &Repository,
    path: &[u8],
    empty: crate::object::ObjectId,
) -> io::Result<Tracked> {
    let (dir, name) = parent(repo, path, false)?;
    let stat = at::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(invalid("track requires a regular file"));
    }
    let mode = if stat.st_mode & 0o100 != 0 {
        Mode::Executable
    } else {
        Mode::File
    };
    Ok(Tracked {
        mode,
        id: empty,
        intent: true,
    })
}

fn read_error(path: &[u8], error: io::Error) -> io::Error {
    let path = std::ffi::OsStr::from_bytes(path);
    io::Error::new(error.kind(), format!("cannot read {path:?}: {error}"))
}

/// Match read_at's no-follow policy even on the metadata-only fast path.
pub(crate) fn metadata(repo: &Repository, path: &[u8]) -> io::Result<std::fs::Metadata> {
    let (dir, name) = parent(repo, path, false)?;
    let meta = at::openat(dir, name, READ, at::Mode::empty())
        .map_err(io::Error::from)
        .and_then(|fd| File::from(fd).metadata())
        .map_err(|e| read_error(path, e))?;
    if !meta.is_file() {
        return Err(invalid("expected a regular file"));
    }
    Ok(meta)
}

pub fn file(repo: &Repository, path: &[u8]) -> io::Result<Option<(Tracked, Blob)>> {
    let read = || {
        let (dir, name) = parent(repo, path, false)?;
        read_at(repo, &dir, name).map_err(|e| read_error(path, e))
    };
    match read() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

pub(crate) fn alias(path: &[u8]) -> io::Error {
    invalid(format!(
        "tracked name {:?} aliases a different worktree spelling; forget the old name before tracking the new one",
        String::from_utf8_lossy(path)
    ))
}

/// A selective save must not walk unrelated subtrees. For files actually
/// opened, check each component against the names returned by its parent.
#[derive(Default)]
pub(crate) struct Spellings(BTreeMap<Vec<u8>, BTreeSet<Vec<u8>>>);

impl Spellings {
    pub fn check(&mut self, repo: &Repository, mut path: &[u8]) -> io::Result<()> {
        loop {
            let split = path.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
            let (prefix, name) = path.split_at(split);
            if let Some(names) = self.0.get(prefix) {
                // A previous check already verified this directory's ancestors.
                return if names.contains(name) {
                    Ok(())
                } else {
                    Err(alias(path))
                };
            }
            let (dir, _) = parent(repo, path, false)?;
            let mut names = BTreeSet::new();
            for entry in Dir::read_from(&dir)? {
                names.insert(entry?.file_name().to_bytes().to_vec());
            }
            if !names.contains(name) {
                return Err(alias(path));
            }
            self.0.insert(prefix.to_vec(), names);
            if split == 0 {
                return Ok(());
            }
            path = &prefix[..split - 1];
        }
    }
}

/// Lookup can succeed for two index names that alias one directory entry.
/// Compare the actual directory spellings before removing any tracked name.
pub(crate) fn check_names(repo: &Repository, files: &Snapshot) -> io::Result<()> {
    let actual = paths(repo)?;
    for name in files.keys().filter(|p| !actual.contains(*p)) {
        match metadata(repo, name) {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            Ok(_) => {
                return Err(invalid(
                    "tracked name aliases a different worktree spelling",
                ))
            }
        }
    }
    Ok(())
}

pub(crate) const CAPTURE: &str = "worktree-capture";

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn move_exclusive(from: &File, src: &[u8], to: &File, dst: &[u8]) -> io::Result<()> {
    at::renameat_with(from, src, to, dst, at::RenameFlags::NOREPLACE)?;
    Ok(())
}
#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
fn move_exclusive(_: &File, _: &[u8], _: &File, _: &[u8]) -> io::Result<()> {
    Err(io::Error::new(
        ErrorKind::Unsupported,
        "exclusive rename required",
    ))
}

/// The caller has persisted the original blob and a recovery journal.
/// Capture first: hashing an open file and then unlinking its old *name*
/// could discard a different inode installed by an editor during the read.
pub fn remove(repo: &Repository, path: &[u8], expected: Tracked) -> io::Result<()> {
    let (dir, name) = parent(repo, path, false)?;
    let private = File::open(repo.git_dir())?;
    let slot = CAPTURE.as_bytes();
    move_exclusive(&dir, name, &private, slot)?;
    if !matches!(read_at(repo,&private,slot),Ok((file,_)) if file==expected) {
        move_exclusive(&private, slot, &dir, name).map_err(|_| {
            invalid("preserve .cogit/worktree-capture and the new working file before recovery")
        })?;
        return Err(invalid("file changed during operation; retry"));
    }
    at::unlinkat(private, slot, AtFlags::empty())?;
    Ok(())
}

pub fn create(repo: &Repository, path: &[u8], entry: Tracked) -> io::Result<()> {
    let blob = repo.objects().read_blob(&entry.id)?;
    let (dir, name) = parent(repo, path, true)?;
    // A complete temporary inode, published without replacing a late arrival.
    let mode = if entry.mode == Mode::Executable {
        0o755
    } else {
        0o644
    };
    let mut file = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(mode))
        .tempfile_in(repo.git_dir())?;
    file.write_all(blob.content())?;
    file.as_file().sync_all()?;
    at::linkat(at::CWD, file.path(), dir, name, AtFlags::empty())?;
    Ok(())
}

/// Return all leaf paths, including symlinks as opaque names. Never recurse into metadata.
pub fn paths(repo: &Repository) -> io::Result<BTreeSet<Vec<u8>>> {
    let mut names = BTreeSet::new();
    walk(root(repo)?, &[], 0, &mut names, &|_, _| Ok(true))?;
    Ok(names)
}

/// Track and pick must not flatten another checkout into this repository.
/// Do not just omit its files: pick could stage deletions of existing entries.
pub(crate) fn staging_paths(
    repo: &Repository,
    selected: &[Vec<u8>],
    index: &Snapshot,
    ignore: &Ignore,
) -> io::Result<BTreeSet<Vec<u8>>> {
    let mut names = BTreeSet::new();
    let enter = |dir: &File, path: &[u8]| {
        if !selected.iter().any(|p| within(path, p) || within(p, path)) {
            return Ok(true);
        }
        // A linked checkout has a .git file, not a directory. Never follow it.
        for marker in [".git", ".cogit"] {
            match at::statat(dir, marker, AtFlags::SYMLINK_NOFOLLOW) {
                Err(Errno::NOENT) => continue,
                Err(e) => return Err(e.into()),
                Ok(_) => {
                    let mut prefix = path.to_vec();
                    prefix.push(b'/');
                    if ignore.matches(&prefix) && !index.keys().any(|p| p.starts_with(&prefix)) {
                        return Ok(false);
                    }
                    return Err(invalid(format!(
                        "nested repository at {:?}; select files outside it or ignore the untracked directory",
                        String::from_utf8_lossy(path)
                    )));
                }
            }
        }
        Ok(true)
    };
    walk(root(repo)?, &[], 0, &mut names, &enter)?;
    Ok(names)
}

fn walk(
    dir: File,
    prefix: &[u8],
    depth: usize,
    names: &mut BTreeSet<Vec<u8>>,
    enter: &impl Fn(&File, &[u8]) -> io::Result<bool>,
) -> io::Result<()> {
    if depth >= MAX_DEPTH {
        return Err(invalid("directory nesting limit exceeded"));
    }
    for item in Dir::read_from(&dir)? {
        let item = item?;
        let name = item.file_name().to_bytes();
        if crate::repository::reserved_component(name) {
            continue;
        }
        let mut path = prefix.to_vec();
        path.extend(name);
        let stat = at::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
            let sub = at::openat(&dir, name, READ | OFlags::DIRECTORY, at::Mode::empty())?.into();
            if enter(&sub, &path)? {
                path.push(b'/');
                walk(sub, &path, depth + 1, names, enter)?;
            }
        } else {
            names.insert(path);
        }
    }
    Ok(())
}

pub fn tracked(
    repo: &Repository,
    index: &Snapshot,
    paths: &BTreeSet<Vec<u8>>,
) -> io::Result<Snapshot> {
    crate::index::scan(repo, index, paths).map(|(entries, _)| entries)
}

/// Small, documented subset: root .gitignore and info/exclude, literals and *.ext.
#[derive(Default)]
pub struct Ignore(Vec<Vec<u8>>);
impl Ignore {
    pub fn load(repo: &Repository) -> io::Result<Self> {
        let mut rules = Self::default();
        if let Some((_, blob)) = file(repo, b".gitignore")? {
            rules.extend(blob.content());
        }
        let info = repo.git_dir().join("info");
        match std::fs::symlink_metadata(&info) {
            Ok(meta) if meta.is_dir() => {
                match at::open(info.join("exclude"), READ, at::Mode::empty()) {
                    Ok(fd) => {
                        let mut f = File::from(fd);
                        if !f.metadata()?.is_file() {
                            return Err(invalid("invalid exclude file"));
                        }
                        let mut raw = Vec::new();
                        f.read_to_end(&mut raw)?;
                        rules.extend(&raw);
                    }
                    Err(Errno::NOENT) => (),
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(_) => return Err(invalid("invalid info directory")),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        Ok(rules)
    }
    fn extend(&mut self, bytes: &[u8]) {
        for raw in bytes.split(|&c| c == b'\n') {
            let line = raw.trim_ascii();
            if line.is_empty() || line.starts_with(b"#") {
                continue;
            }
            self.0.push(line.to_vec());
        }
    }
    pub fn matches(&self, path: &[u8]) -> bool {
        self.0.iter().any(|rule| {
            let dir = rule.ends_with(b"/");
            let pat = rule.strip_suffix(b"/").unwrap_or(rule);
            if pat.contains(&b'/') {
                let pat = pat.strip_prefix(b"/").unwrap_or(pat);
                return within(path, pat) && (!dir || path != pat);
            }
            let mut parts = path.split(|&b| b == b'/').peekable();
            while let Some(name) = parts.next() {
                if dir && parts.peek().is_none() {
                    break;
                }
                if name == pat
                    || pat
                        .strip_prefix(b"*")
                        .is_some_and(|suffix| name.ends_with(suffix))
                {
                    return true;
                }
            }
            false
        })
    }
}
