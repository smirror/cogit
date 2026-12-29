//! Loose references. Every ref path is relative to a validated repository;
//! never let a symbolic ref or a filesystem symlink escape that directory.
use crate::object::store::ObjectStore;
use crate::object::{Object, ObjectId};
use crate::repository::Repository;
use rustix::fs::{mkdirat, open, openat, renameat, unlinkat, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};

const MAX_DEPTH: usize = 16;
const MAX_REF_BYTES: u64 = 4096;
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Debug, Eq, PartialEq)]
pub struct ResolvedRef {
    chain: Vec<String>,
    pub id: Option<ObjectId>,
}

impl ResolvedRef {
    pub fn target(&self) -> &str {
        self.chain.last().unwrap()
    }

    /// History edits may change one ordinary local branch, never detached
    /// HEAD, a tag, or the target of a branch alias.
    pub fn local_tip(&self) -> io::Result<ObjectId> {
        if self.chain.len() != 2
            || self.chain[0] != "HEAD"
            || !self.target().starts_with("refs/heads/")
        {
            return Err(invalid(
                "history edits require HEAD to point directly to a local branch",
            ));
        }
        self.id
            .ok_or_else(|| invalid("no save to edit on this branch"))
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.into())
}

fn validate(name: &str) -> io::Result<()> {
    if name == "HEAD" {
        return Ok(());
    }
    if !name.starts_with("refs/")
        || name.len() > MAX_REF_BYTES as usize - 6
        || name.contains("..")
        || name.contains("@{")
        || name.ends_with('.')
        || name
            .bytes()
            .any(|c| c <= b' ' || c == 127 || b"~^:?*[\\".contains(&c))
        || name.split('/').any(|s| {
            s.is_empty() || s.starts_with('.') || s.to_ascii_lowercase().ends_with(".lock")
        })
    {
        return Err(invalid(format!(
            "invalid ref name {name:?}; use HEAD or refs/<namespace>/<name>"
        )));
    }
    Ok(())
}

/// Open one component at a time without following links. Keep the directory
/// descriptor for both creating the lock and publishing it by rename.
fn parent<'a>(repo: &Repository, name: &'a str, create: bool) -> io::Result<(File, &'a str)> {
    validate(name)?;
    let mut dir = open(repo.git_dir(), DIRECTORY, Mode::empty())?;
    let mut components = name.split('/');
    let leaf = components.next_back().unwrap();
    for part in components {
        dir = match openat(&dir, part, DIRECTORY, Mode::empty()) {
            Err(Errno::NOENT) if create => {
                match mkdirat(&dir, part, Mode::from_raw_mode(0o777)) {
                    Ok(()) | Err(Errno::EXIST) => (),
                    Err(e) => return Err(e.into()),
                }
                openat(&dir, part, DIRECTORY, Mode::empty())?
            }
            result => result?,
        };
    }
    Ok((dir.into(), leaf))
}

pub(crate) fn loose_value(repo: &Repository, name: &str) -> io::Result<Option<String>> {
    match read_loose(repo, name) {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == ErrorKind::NotFound && name != "HEAD" => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_loose(repo: &Repository, name: &str) -> io::Result<String> {
    let (dir, leaf) = parent(repo, name, false)?;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = File::from(openat(dir, leaf, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(invalid("expected a regular loose ref file"));
    }
    let mut line = String::new();
    file.take(MAX_REF_BYTES + 1).read_to_string(&mut line)?;
    if line.len() as u64 > MAX_REF_BYTES {
        return Err(invalid("oversized loose ref"));
    }
    if line.ends_with('\n') {
        line.pop();
    }
    Ok(line)
}

impl Repository {
    pub fn objects(&self) -> ObjectStore {
        ObjectStore::new(self.git_dir().join("objects"))
    }

    /// Resolve symbolic chains. A missing loose target is distinct from a
    /// malformed ref or a target which might be present only in packed-refs.
    pub fn resolve_ref(&self, name: &str) -> io::Result<ResolvedRef> {
        let mut chain = vec![name.to_owned()];
        loop {
            let current = chain.last().unwrap();
            let line = match read_loose(self, current) {
                Err(e) if e.kind() == ErrorKind::NotFound && current != "HEAD" => {
                    match fs::symlink_metadata(self.git_dir().join("packed-refs")) {
                        Ok(_) => {
                            return Err(io::Error::new(
                                ErrorKind::Unsupported,
                                "packed-refs unsupported; cannot determine missing loose ref",
                            ))
                        }
                        Err(e) if e.kind() == ErrorKind::NotFound => {
                            return Ok(ResolvedRef { chain, id: None })
                        }
                        Err(e) => return Err(e),
                    }
                }
                other => other?,
            };
            if let Some(next) = line.strip_prefix("ref: ") {
                if !next.starts_with("refs/")
                    || chain.len() >= MAX_DEPTH
                    || chain.iter().any(|s| s == next)
                {
                    return Err(invalid("invalid, cyclic or too deep symbolic reference"));
                }
                chain.push(next.to_owned());
                continue;
            }
            let id: ObjectId = line
                .parse()
                .map_err(|_| invalid(format!("invalid object ID in {current}")))?;
            if id.as_bytes() == &[0; 20] {
                return Err(invalid("null object ID in ref"));
            }
            return Ok(ResolvedRef {
                chain,
                id: Some(id),
            });
        }
    }

    /// Resolve short names only when a branch and a tag cannot be confused.
    pub fn revision(&self, spec: &str) -> io::Result<(ObjectId, Object)> {
        let id = if let Ok(id) = spec.parse::<ObjectId>() {
            id
        } else {
            let name = if spec == "HEAD" || spec.starts_with("refs/") {
                spec.to_owned()
            } else {
                let branch = format!("refs/heads/{spec}");
                let tag = format!("refs/tags/{spec}");
                let has_branch = self.resolve_ref(&branch)?.id.is_some();
                match self.resolve_ref(&tag) {
                    Ok(t) if t.id.is_some() && has_branch => {
                        return Err(invalid(
                            "ambiguous name; specify refs/heads/... or refs/tags/...",
                        ))
                    }
                    Ok(t) if t.id.is_some() => tag,
                    Err(e) if !(has_branch && e.kind() == ErrorKind::Unsupported) => return Err(e),
                    _ => branch,
                }
            };
            let resolved = self.resolve_ref(&name)?;
            resolved.id.ok_or_else(|| {
                io::Error::new(
                    ErrorKind::NotFound,
                    format!(
                        "unborn or missing ref {}; supply an existing branch or full ID",
                        resolved.target()
                    ),
                )
            })?
        };
        Ok((id, self.objects().read(&id)?))
    }

    /// Compare-and-swap: None requires a new ref, never an unconditional write.
    pub fn update_ref(
        &self,
        name: &str,
        new: ObjectId,
        expected: Option<ObjectId>,
    ) -> io::Result<()> {
        let before = self.resolve_ref(name)?;
        if before.id != expected {
            return Err(changed());
        }
        self.update_resolved(&before, new)
    }

    /// Require the same entire symbolic chain as the caller read, even if two
    /// branches happen to point to the same commit.
    pub fn update_resolved(&self, before: &ResolvedRef, new: ObjectId) -> io::Result<()> {
        let object = self.objects().read(&new)?;
        if before
            .chain
            .iter()
            .any(|n| n == "HEAD" || n.starts_with("refs/heads/"))
            && !matches!(object, Object::Commit(_))
        {
            return Err(invalid("HEAD and local branches must point to a commit"));
        }
        self.publish(before, new)
    }

    fn publish(&self, before: &ResolvedRef, new: ObjectId) -> io::Result<()> {
        // Lock the symbolic links as well: a concurrent switch must not redirect
        // an update. Acquisition is non-blocking; on failure drop only our locks.
        let mut locks = Vec::new();
        for name in &before.chain {
            locks.push(RefLock::acquire(self, name)?);
        }
        if self.resolve_ref(&before.chain[0])? != *before {
            return Err(changed());
        }
        locks.last_mut().unwrap().publish(new)
    }
}

/// Expected loose ref values for a small compare-and-swap transaction. None
/// means the name must be absent. Unchanged names act as read locks.
pub(crate) type Values = std::collections::BTreeMap<String, Option<String>>;

impl ResolvedRef {
    pub(crate) fn values(&self) -> Values {
        let mut values = Values::new();
        for pair in self.chain.windows(2) {
            values.insert(pair[0].clone(), Some(format!("ref: {}", pair[1])));
        }
        values.insert(self.target().to_owned(), self.id.map(|id| id.to_string()));
        values
    }
}

pub(crate) struct Transaction<'a> {
    locks: Vec<(&'a str, RefLock<'a>)>,
}

impl<'a> Transaction<'a> {
    pub(crate) fn lock(repo: &Repository, before: &'a Values, after: &Values) -> io::Result<Self> {
        Self::prepare(repo, before, after, true)
    }

    /// Check the same ref values and types without creating even a lock file.
    pub(crate) fn preview(repo: &Repository, before: &'a Values, after: &Values) -> io::Result<()> {
        Self::prepare(repo, before, after, false).map(drop)
    }

    fn prepare(
        repo: &Repository,
        before: &'a Values,
        after: &Values,
        acquire: bool,
    ) -> io::Result<Self> {
        if before.keys().ne(after.keys()) {
            return Err(invalid("inconsistent ref set"));
        }
        let mut locks = Vec::new();
        for (name, old) in before {
            let new = &after[name];
            if new != old {
                if name != "HEAD"
                    && !name.starts_with("refs/heads/")
                    && !name.starts_with("refs/tags/")
                {
                    return Err(invalid("unsupported ref change"));
                }
                if name == "HEAD" && new.is_none() {
                    return Err(invalid("cannot remove HEAD"));
                }
                if let Some(value) = new {
                    if let Some(target) = value.strip_prefix("ref: ") {
                        validate(target)?;
                        if name != "HEAD"
                            || !target.starts_with("refs/heads/")
                            || !after.contains_key(target)
                        {
                            return Err(invalid("invalid symbolic ref change"));
                        }
                    } else {
                        let id = value.parse().map_err(|_| invalid("invalid new ref ID"))?;
                        if !matches!(repo.objects().read(&id)?, Object::Commit(_)) {
                            return Err(invalid("expected a commit"));
                        }
                    }
                }
            }
            if acquire {
                locks.push((name.as_str(), RefLock::acquire(repo, name)?));
            }
            let actual = loose_value(repo, name)?;
            if &actual != old {
                return Err(changed());
            }
            if !acquire {
                match fs::symlink_metadata(repo.git_dir().join(format!("{name}.lock"))) {
                    Ok(_) => {
                        return Err(invalid(format!(
                            "{name} locked; retry after the other writer finishes"
                        )))
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => (),
                    Err(e) => return Err(e),
                }
            }
        }
        // Never reveal an older packed value when deleting a loose name.
        match fs::symlink_metadata(repo.git_dir().join("packed-refs")) {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            Ok(_) => return Err(invalid("packed-refs unsupported")),
        }
        locks.sort_by_key(|(name, _)| {
            if after[*name].is_none() {
                2
            } else if *name == "HEAD" {
                1
            } else {
                0
            }
        });
        Ok(Self { locks })
    }

    /// Create destinations before moving HEAD, and remove sources last. A late
    /// failure may leave both names, never an unreferenced branch in transit.
    pub(crate) fn publish(&mut self, before: &Values, after: &Values) -> io::Result<()> {
        for (name, lock) in &mut self.locks {
            if before[*name] == after[*name] {
                continue;
            }
            if let Some(value) = &after[*name] {
                lock.publish(value)?;
            } else {
                unlinkat(&lock.dir, lock.leaf, AtFlags::empty())?;
            }
        }
        Ok(())
    }
}

/// Hold both the current symbolic chain and the branch being read while a
/// checkout or merge prepares its files. The last operation publishes HEAD.
pub(crate) struct LockedHead<'a> {
    locks: Vec<RefLock<'a>>,
    leaf: usize,
}

impl<'a> LockedHead<'a> {
    pub fn acquire(
        repo: &Repository,
        head: &'a ResolvedRef,
        source: Option<&'a ResolvedRef>,
    ) -> io::Result<Self> {
        let mut locks = Vec::new();
        for name in &head.chain {
            locks.push(RefLock::acquire(repo, name)?);
        }
        let leaf = locks.len() - 1;
        if let Some(source) = source {
            for name in &source.chain {
                if !head.chain.contains(name) {
                    locks.push(RefLock::acquire(repo, name)?);
                }
            }
            if repo.resolve_ref(&source.chain[0])? != *source {
                return Err(changed());
            }
        }
        if repo.resolve_ref("HEAD")? != *head {
            return Err(changed());
        }
        Ok(Self { locks, leaf })
    }

    pub fn switch(&mut self, target: &str) -> io::Result<()> {
        validate(target)?;
        self.locks[0].publish(format!("ref: {target}"))
    }

    pub fn advance(&mut self, id: ObjectId) -> io::Result<()> {
        self.locks[self.leaf].publish(id)
    }

    /// Establish a durable name before changing the index or the branch tip.
    /// Repeating an edit of the same commit can reuse its exact backup only.
    pub fn back_up_tip(&self, repo: &Repository, head: &ResolvedRef) -> io::Result<()> {
        let old = head.local_tip()?;
        match fs::symlink_metadata(repo.git_dir().join("packed-refs")) {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            Ok(_) => return Err(invalid("cannot edit history with packed-refs")),
        }
        let name = format!("refs/cogit/backup/{old}");
        let mut lock = RefLock::acquire(repo, &name)?;
        let backup = repo.resolve_ref(&name)?;
        if backup.target() != name || backup.id.is_some_and(|id| id != old) {
            return Err(invalid(format!(
                "unexpected backup ref {name}; refusing to overwrite it"
            )));
        }
        if backup.id.is_none() {
            lock.publish(old)?;
        }
        Ok(())
    }

    /// Undo the first save. Keep symbolic HEAD; only its locked loose target
    /// disappears. The lock file stays in place until the transaction ends.
    pub fn make_unborn(&self) -> io::Result<()> {
        let branch = &self.locks[self.leaf];
        unlinkat(&branch.dir, branch.leaf, AtFlags::empty())?;
        Ok(())
    }
}

fn changed() -> io::Error {
    io::Error::new(
        ErrorKind::AlreadyExists,
        "ref changed; check rev-parse and retry with the current ID",
    )
}

struct RefLock<'a> {
    dir: File,
    leaf: &'a str,
    lock: String,
    file: File,
    published: bool,
}

impl<'a> RefLock<'a> {
    fn acquire(repo: &Repository, name: &'a str) -> io::Result<Self> {
        let (dir, leaf) = parent(repo, name, true)?;
        let lock = format!("{leaf}.lock");
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = openat(&dir, lock.as_str(), flags, Mode::from_raw_mode(0o666)).map_err(|e| {
            if e == Errno::EXIST {
                io::Error::new(
                    ErrorKind::AlreadyExists,
                    format!("{name} locked; retry after the other writer finishes"),
                )
            } else {
                e.into()
            }
        })?;
        Ok(Self {
            dir,
            leaf,
            lock,
            file: file.into(),
            published: false,
        })
    }

    fn publish(&mut self, value: impl std::fmt::Display) -> io::Result<()> {
        writeln!(self.file, "{value}")?;
        self.file.sync_all()?;
        renameat(&self.dir, self.lock.as_str(), &self.dir, self.leaf)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for RefLock<'_> {
    fn drop(&mut self) {
        if !self.published {
            let _ = unlinkat(&self.dir, self.lock.as_str(), AtFlags::empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_time_recheck_catches_changed_oid_and_retargeted_head() {
        let root = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(root.path()).unwrap();
        let before = repo.resolve_ref("HEAD").unwrap();
        let heads = repo.git_dir().join("refs/heads");
        let other = ObjectId::from_bytes([1; 20]);
        let new = ObjectId::from_bytes([2; 20]);
        fs::write(heads.join("main"), other.to_string()).unwrap();
        assert!(repo.publish(&before, new).is_err());
        assert_eq!(repo.resolve_ref("HEAD").unwrap().id, Some(other));
        let before = repo.resolve_ref("HEAD").unwrap();
        fs::write(heads.join("topic"), other.to_string()).unwrap();
        fs::write(repo.git_dir().join("HEAD"), "ref: refs/heads/topic\n").unwrap();
        assert!(repo.publish(&before, new).is_err());
        assert_eq!(repo.resolve_ref("HEAD").unwrap().id, Some(other));
        assert_eq!(repo.resolve_ref("refs/heads/main").unwrap().id, Some(other));
        assert!(!repo.git_dir().join("HEAD.lock").exists());
        assert!(!heads.join("main.lock").exists());
    }
}
