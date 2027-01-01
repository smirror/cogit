//! Git files and reftable backends. Every ref path is relative to a validated repository;
//! never let a symbolic ref or a filesystem symlink escape that directory.
pub(crate) mod convert;
mod packed;
mod reflog;
pub(crate) mod reftable;
use crate::object::store::ObjectStore;
use crate::object::{HashKind, Object, ObjectId};
use crate::repository::Repository;
pub(crate) use packed::Cache as PackedCache;
use packed::{Packed, Removal};
use reflog::{HeadLogs, Logs};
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

pub(crate) fn validate(name: &str) -> io::Result<()> {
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

/// APFS may open `Main` for `main`, but packed names are byte-exact. Ask
/// the kernel for the opened component instead of scanning all its siblings.
#[cfg(target_vendor = "apple")]
fn exact_component(fd: &impl std::os::fd::AsFd, expected: &str) -> io::Result<()> {
    // Even ENOENT here is not an absent loose name: open already succeeded.
    let path = rustix::fs::getpath(fd)
        .map_err(|e| invalid(format!("cannot verify ref component {expected:?}: {e}")))?;
    if path.as_bytes().rsplit(|b| *b == b'/').next() != Some(expected.as_bytes()) {
        return Err(invalid(format!(
            "use the exact spelling of ref component {expected:?}"
        )));
    }
    Ok(())
}

/// Open one component at a time without following links. Keep the directory
/// descriptor for both creating the lock and publishing it by rename.
/// Internal paths are fixed strings or derived from a validated ref name.
fn path_parent<'a>(repo: &Repository, name: &'a str, create: bool) -> io::Result<(File, &'a str)> {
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
        #[cfg(target_vendor = "apple")]
        exact_component(&dir, part)?;
    }
    Ok((dir.into(), leaf))
}

// The recovery journal stores *logical* values, not the storage layout.
// A repack by Git must not look like an interrupted deletion.
pub(crate) fn loose_value(repo: &Repository, name: &str) -> io::Result<Option<String>> {
    if repo.reftable()? {
        return reftable::read_value(repo, name);
    }
    match read_loose(repo, name) {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == ErrorKind::NotFound && name != "HEAD" => {
            repo.packed_refs.read(repo)?.lookup(name)
        }
        Err(e) if e.kind() == ErrorKind::IsADirectory && name != "HEAD" => {
            // An empty directory left after a deletion is not a loose tip.
            // Never use it to mask or expose an exact packed entry.
            if repo.packed_refs.read(repo)?.lookup(name)?.is_some() {
                return Err(e);
            }
            empty_dirs(repo, name, false)?;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

// Walk descriptor-relative, including locks and dotfiles. Only rmdir may
// remove an obstruction: never recursively unlink a foreign ref or lock.
fn subtree(repo: &Repository, root: &str) -> io::Result<(Vec<String>, Vec<String>)> {
    let mut dirs = vec![root.to_owned()];
    let mut files = Vec::new();
    let mut i = 0;
    while i < dirs.len() {
        let (parent, leaf) = path_parent(repo, &dirs[i], false)?;
        let dir = openat(parent, leaf, DIRECTORY, Mode::empty())?;
        #[cfg(target_vendor = "apple")]
        exact_component(&dir, leaf)?;
        for entry in rustix::fs::Dir::read_from(&dir)? {
            let entry = entry?;
            let part = entry
                .file_name()
                .to_str()
                .map_err(|_| invalid("non-UTF8 ref name"))?;
            if matches!(part, "." | "..") {
                continue;
            }
            let path = format!("{}/{part}", dirs[i]);
            validate(path.strip_prefix("logs/").unwrap_or(&path))?;
            if entry.file_type() == rustix::fs::FileType::Directory {
                dirs.push(path);
            } else {
                files.push(path);
            }
        }
        i += 1;
    }
    Ok((dirs, files))
}

fn remove_dirs(repo: &Repository, dirs: Vec<String>) -> io::Result<()> {
    for path in dirs.iter().rev() {
        let (dir, leaf) = path_parent(repo, path, false)?;
        unlinkat(dir, leaf, AtFlags::REMOVEDIR)?;
    }
    Ok(())
}

fn empty_dirs(repo: &Repository, name: &str, remove: bool) -> io::Result<()> {
    let (dirs, files) = subtree(repo, name)?;
    if !files.is_empty() {
        return Err(invalid("ref directory is not empty"));
    }
    if remove {
        remove_dirs(repo, dirs)?;
    }
    Ok(())
}

fn regular(repo: &Repository, path: &str) -> io::Result<File> {
    let (dir, leaf) = path_parent(repo, path, false)?;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = File::from(openat(dir, leaf, flags, Mode::empty())?);
    #[cfg(target_vendor = "apple")]
    exact_component(&file, leaf)?;
    let meta = file.metadata()?;
    if meta.is_dir() {
        return Err(ErrorKind::IsADirectory.into());
    }
    if !meta.is_file() {
        return Err(invalid(format!("expected a regular file: {path}")));
    }
    Ok(file)
}

fn read_loose(repo: &Repository, name: &str) -> io::Result<String> {
    validate(name)?;
    let file = regular(repo, name)?;
    let mut line = String::new();
    file.take(MAX_REF_BYTES + 1).read_to_string(&mut line)?;
    if line.len() as u64 > MAX_REF_BYTES {
        return Err(invalid("oversized loose ref"));
    }
    if line.ends_with('\n') {
        line.pop();
    }
    // Recovery can compare raw values without resolving the chain.
    if !line.starts_with("ref: ") && line.len() != repo.hash_kind().hex_len() {
        return Err(invalid(format!("invalid object ID in {name}")));
    }
    Ok(line)
}

fn resolve_with(
    hash: HashKind,
    name: &str,
    mut lookup: impl FnMut(&str) -> io::Result<Option<String>>,
) -> io::Result<ResolvedRef> {
    let mut chain = vec![name.to_owned()];
    loop {
        let current = chain.last().unwrap();
        validate(current)?;
        let Some(line) = lookup(current)? else {
            return Ok(ResolvedRef { chain, id: None });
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
        let id = hash
            .parse(&line)
            .map_err(|_| invalid(format!("invalid object ID in {current}")))?;
        if id.is_zero() {
            return Err(invalid("null object ID in ref"));
        }
        return Ok(ResolvedRef {
            chain,
            id: Some(id),
        });
    }
}

impl Repository {
    fn prepare_slot(&self, name: &str, apply: bool) -> io::Result<()> {
        self.check_ref_slot(name)?;
        reflog::prepare_slot(self, name, apply)?;
        if apply && matches!(regular(self, name), Err(e) if e.kind() == ErrorKind::IsADirectory) {
            empty_dirs(self, name, true)?;
        }
        Ok(())
    }

    pub fn objects(&self) -> ObjectStore {
        ObjectStore::with_hash(self.git_dir().join("objects"), self.hash_kind())
            .sharing(&self.packs)
    }

    /// Resolve symbolic chains. Only absence allows a fallback to packed-refs.
    pub fn resolve_ref(&self, name: &str) -> io::Result<ResolvedRef> {
        if self.reftable()? {
            return reftable::resolve(self, name);
        }
        resolve_with(self.hash_kind(), name, |n| loose_value(self, n))
    }

    /// Resolve short names only when a branch and a tag cannot be confused.
    pub fn revision(&self, spec: &str) -> io::Result<(ObjectId, Object)> {
        let commit = spec.ends_with("^{commit}");
        let peeled = spec
            .strip_suffix("^{commit}")
            .or_else(|| spec.strip_suffix("^{}"));
        let spec = peeled.unwrap_or(spec);
        let selector = spec.split_once("@{");
        let id = if let Some((name, suffix)) = selector {
            self.reflog_revision(name, suffix)?
        } else if let Ok(id) = spec.parse::<ObjectId>() {
            self.hash_kind().check(id)?
        } else {
            let resolved = if spec == "HEAD" || spec.starts_with("refs/") {
                self.resolve_ref(spec)?
            } else {
                let branch = self.resolve_ref(&format!("refs/heads/{spec}"))?;
                let tag = self.resolve_ref(&format!("refs/tags/{spec}"))?;
                match (branch.id, tag.id) {
                    (Some(_), Some(_)) => {
                        return Err(invalid(
                            "ambiguous name; specify refs/heads/... or refs/tags/...",
                        ))
                    }
                    (_, Some(_)) => tag,
                    _ => branch,
                }
            };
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
        let object = self.objects().read(&id)?;
        if selector.is_some() && !matches!(object, Object::Commit(_)) {
            return Err(invalid("expected commit in branch reflog"));
        }
        if peeled.is_none() {
            return Ok((id, object));
        }
        let result = self.peel(id, object)?;
        if commit && !matches!(result.1, Object::Commit(_)) {
            return Err(invalid("expected a commit"));
        }
        Ok(result)
    }

    /// History and tree consumers want the target, unlike rev-parse and cat-file.
    pub fn peeled_revision(&self, spec: &str) -> io::Result<(ObjectId, Object)> {
        let (id, object) = self.revision(spec)?;
        self.peel(id, object)
    }

    pub(crate) fn peel(
        &self,
        mut id: ObjectId,
        mut object: Object,
    ) -> io::Result<(ObjectId, Object)> {
        let mut depth = 0;
        while let Object::Tag(tag) = object {
            depth += 1;
            if depth > MAX_DEPTH {
                return Err(invalid("too many nested tags"));
            }
            id = tag.target();
            object = self.objects().read(&id)?;
            if object.kind() != tag.target_kind() {
                return Err(invalid("tag target type mismatch"));
            }
        }
        Ok((id, object))
    }

    pub(crate) fn check_tip(&self, name: &str, id: ObjectId) -> io::Result<()> {
        let mut object = self.objects().read(&id)?;
        if name.starts_with("refs/tags/") {
            object = self.peel(id, object)?.1;
        }
        if !matches!(object, Object::Commit(_)) {
            return Err(invalid("expected a commit"));
        }
        Ok(())
    }

    /// Compare-and-swap: None requires a new ref, never an unconditional write.
    pub fn update_ref(
        &self,
        name: &str,
        new: ObjectId,
        expected: Option<ObjectId>,
    ) -> io::Result<()> {
        self.update_resolved(&self.expect_ref(name, new, expected)?, new)
    }

    fn expect_ref(
        &self,
        name: &str,
        new: ObjectId,
        expected: Option<ObjectId>,
    ) -> io::Result<ResolvedRef> {
        self.hash_kind().check(new)?;
        if let Some(old) = expected {
            self.hash_kind().check(old)?;
        }
        let before = self.resolve_ref(name)?;
        if before.id != expected {
            return Err(changed());
        }
        Ok(before)
    }

    /// Require the same entire symbolic chain as the caller read, even if two
    /// branches happen to point to the same commit.
    pub fn update_resolved(&self, before: &ResolvedRef, new: ObjectId) -> io::Result<()> {
        if let Some(old) = before.id {
            self.hash_kind().check(old)?;
        }
        let object = self.objects().read(&new)?;
        if before.chain.iter().any(|n| commit_only(n)) && !matches!(object, Object::Commit(_)) {
            return Err(invalid("HEAD and local branches must point to a commit"));
        }
        self.publish(before, new)
    }

    fn publish(&self, before: &ResolvedRef, new: ObjectId) -> io::Result<()> {
        if self.reftable()? {
            return reftable::Writer::acquire(self)?.update(before, Some(new), true);
        }
        // Lock the symbolic links as well: a concurrent switch must not redirect
        // an update. Acquisition is non-blocking; on failure drop only our locks.
        Packed::read(self)?.lookup(before.target())?;
        let head;
        let mut locks = Vec::new();
        let mut values = before.values();
        if !values.contains_key("HEAD") {
            head = self.resolve_ref("HEAD")?;
            if head.target() == before.target() {
                for name in &head.chain {
                    if !values.contains_key(name) {
                        locks.push(RefLock::acquire(self, name)?);
                    }
                }
                if self.resolve_ref("HEAD")? != head {
                    return Err(changed());
                }
                values.extend(head.values());
            }
        }
        for name in &before.chain {
            locks.push(RefLock::acquire(self, name)?);
        }
        if self.resolve_ref(&before.chain[0])? != *before {
            return Err(changed());
        }
        if before.id.is_none() {
            self.prepare_slot(before.target(), true)?;
        }
        let mut after = values.clone();
        after.insert(before.target().into(), Some(new.to_string()));
        let logs = Logs::prepare(self, &values, &after, "update-ref")?;
        locks.last_mut().unwrap().publish(new)?;
        logs.append()
    }
}

/// Expected effective ref values for a small compare-and-swap transaction. None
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

pub(crate) fn check_unlocked(repo: &Repository, name: &str) -> io::Result<()> {
    match fs::symlink_metadata(repo.git_dir().join(format!("{name}.lock"))) {
        Ok(_) => Err(invalid(format!(
            "{name} locked; retry after the other writer finishes"
        ))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

// Creation must be reversible, including an unborn branch's first save.
fn check_counterpart(repo: &Repository, name: &str) -> io::Result<()> {
    let other = if let Some(short) = name.strip_prefix("refs/tags/") {
        format!("refs/heads/{short}")
    } else if let Some(short) = name.strip_prefix("refs/heads/") {
        format!("refs/tags/{short}")
    } else {
        return Err(invalid("cannot create HEAD"));
    };
    let opposite = repo.resolve_ref(&other)?;
    if !repo.reftable()? {
        check_unlocked(repo, &other)?;
    }
    if opposite.id.is_some() || opposite.target() != other {
        return Err(invalid("name is already in use"));
    }
    Ok(())
}

/// Names whose tip Git requires to be a commit, not a tag or another object.
pub(crate) fn commit_only(name: &str) -> bool {
    name == "HEAD" || name.starts_with("refs/heads/")
}

fn action(before: &Values, after: &Values) -> &'static str {
    if before.get("HEAD") != after.get("HEAD") {
        "switch"
    } else {
        "ref transaction"
    }
}

pub(crate) struct Transaction<'a> {
    table: Option<reftable::Writer<'a>>,
    removal: Option<Removal>,
    logs: Option<Logs<'a>>,
    locks: Vec<(&'a str, RefLock<'a>)>,
}

impl<'a> Transaction<'a> {
    pub(crate) fn lock(
        repo: &'a Repository,
        before: &'a Values,
        after: &Values,
    ) -> io::Result<Self> {
        Self::prepare(repo, before, after, true)
    }

    /// Check the same ref values and types without creating even a lock file.
    pub(crate) fn preview(
        repo: &'a Repository,
        before: &'a Values,
        after: &Values,
    ) -> io::Result<()> {
        Self::prepare(repo, before, after, false).map(drop)
    }

    fn prepare(
        repo: &'a Repository,
        before: &'a Values,
        after: &Values,
        acquire: bool,
    ) -> io::Result<Self> {
        if before.keys().ne(after.keys()) {
            return Err(invalid("inconsistent ref set"));
        }
        let is_table = repo.reftable()?;
        let table = (is_table && acquire)
            .then(|| reftable::Writer::acquire(repo))
            .transpose()?;
        let packed = (!is_table).then(|| Packed::read(repo)).transpose()?;
        let mut locks = Vec::new();
        let mut deleted = Vec::new();
        for (name, old) in before {
            validate(name)?;
            if let Some(packed) = &packed {
                packed.lookup(name)?;
            }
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
                // A native ambiguous pair must not yield an irreversible
                // deletion: undo checks the same cross-namespace condition.
                if old.is_none() || new.is_none() {
                    check_counterpart(repo, name)?;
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
                        let id = repo
                            .hash_kind()
                            .parse(value)
                            .map_err(|_| invalid("invalid new ref ID"))?;
                        repo.check_tip(name, id)?;
                    }
                } else {
                    let id = repo
                        .hash_kind()
                        .parse(old.as_deref().unwrap())
                        .map_err(|_| invalid("invalid old ref ID"))?;
                    repo.check_tip(name, id)?;
                    deleted.push(name.as_str());
                }
            }
            if is_table {
                continue;
            }
            if acquire {
                locks.push((name.as_str(), RefLock::acquire(repo, name)?));
            }
            let actual = loose_value(repo, name)?;
            if &actual != old {
                return Err(changed());
            }
            if old.is_none() && new.is_some() {
                repo.prepare_slot(name, acquire)?;
            } else if !acquire && (new != old || name == "HEAD") {
                Logs::preflight(repo, name)?;
            }
            if !acquire {
                check_unlocked(repo, name)?;
            }
        }
        if is_table {
            if let Some(writer) = &table {
                writer.preflight(before, after)?;
            } else {
                reftable::preview(repo, before, after)?;
            }
            return Ok(Self {
                table,
                locks,
                removal: None,
                logs: None,
            });
        }
        if !acquire {
            Logs::preview_rename(repo, before, after)?;
        }
        let removal = if deleted.is_empty() {
            None
        } else if acquire {
            Some(Removal::prepare(repo, deleted.into_iter())?)
        } else {
            check_unlocked(repo, "packed-refs")?;
            check_unlocked(repo, "packed-refs.new")?;
            None
        };
        let logs = if acquire {
            Some(Logs::prepare(repo, before, after, action(before, after))?)
        } else {
            None
        };
        locks.sort_by_key(|(name, _)| {
            if after[*name].is_none() {
                2
            } else if *name == "HEAD" {
                1
            } else {
                0
            }
        });
        Ok(Self {
            table: None,
            locks,
            removal,
            logs,
        })
    }

    /// Create destinations before moving HEAD, and remove sources last. A late
    /// failure may leave both names, never an unreferenced branch in transit.
    pub(crate) fn publish(&mut self, before: &Values, after: &Values) -> io::Result<()> {
        if let Some(table) = self.table.take() {
            return table.commit(before, after, action(before, after));
        }
        let logs = self.logs.take().unwrap();
        logs.publish_rename()?;
        for (name, lock) in &mut self.locks {
            if before[*name] == after[*name] {
                continue;
            }
            if let Some(value) = &after[*name] {
                lock.publish(value)?;
            } else {
                self.removal.as_mut().unwrap().publish()?;
                lock.remove()?;
            }
        }
        logs.append()
    }
}

/// Hold both the current symbolic chain and the branch being read while a
/// checkout or merge prepares its files. The last operation publishes HEAD.
pub(crate) struct LockedHead<'a> {
    repo: &'a Repository,
    head: &'a ResolvedRef,
    source: Option<&'a ResolvedRef>,
    locks: Vec<RefLock<'a>>,
    logs: Option<HeadLogs>,
    table: Option<reftable::Writer<'a>>,
    backup: Option<(String, ObjectId)>,
}

impl<'a> LockedHead<'a> {
    pub fn acquire(
        repo: &'a Repository,
        head: &'a ResolvedRef,
        source: Option<&'a ResolvedRef>,
    ) -> io::Result<Self> {
        let mut refs = Self::acquire_recovery(repo, head, source)?;
        if refs.table.is_none() && head.id.is_none() {
            repo.prepare_slot(head.target(), true)?;
        }
        refs.open_logs(&head.chain)?;
        Ok(refs)
    }

    pub fn acquire_for_movement(
        repo: &'a Repository,
        head: &'a ResolvedRef,
        source: Option<&'a ResolvedRef>,
        movement: &crate::workspace::Movement<'_>,
    ) -> io::Result<Self> {
        use crate::workspace::Movement;
        match movement {
            Movement::Stay => Self::acquire_recovery(repo, head, source),
            Movement::Switch(_) => {
                let mut refs = Self::acquire_recovery(repo, head, source)?;
                refs.open_logs(&head.chain[..1])?;
                Ok(refs)
            }
            _ => Self::acquire(repo, head, source),
        }
    }

    fn open_logs(&mut self, names: &[String]) -> io::Result<()> {
        if self.table.is_some() {
            reflog::identity()?;
        } else {
            self.logs = Some(HeadLogs::open(self.repo, names)?);
        }
        Ok(())
    }

    /// Recovery only inspects effective values. Never require a writable log
    /// or a valid identity to finish an already-published ref movement.
    pub fn acquire_recovery(
        repo: &'a Repository,
        head: &'a ResolvedRef,
        source: Option<&'a ResolvedRef>,
    ) -> io::Result<Self> {
        if repo.reftable()? {
            let writer = reftable::Writer::acquire(repo)?;
            writer.check(head)?;
            if let Some(source) = source {
                writer.check(source)?;
            }
            if head.id.is_none() && head.target().starts_with("refs/heads/") {
                check_counterpart(repo, head.target())?;
            }
            return Ok(Self {
                repo,
                head,
                source,
                locks: Vec::new(),
                logs: None,
                table: Some(writer),
                backup: None,
            });
        }
        let packed = Packed::read(repo)?;
        packed.lookup(head.target())?;
        if head.id.is_none() && head.target().starts_with("refs/heads/") {
            check_counterpart(repo, head.target())?;
        }
        let mut locks = Vec::new();
        for name in &head.chain {
            locks.push(RefLock::acquire(repo, name)?);
        }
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
        Ok(Self {
            repo,
            head,
            source,
            locks,
            logs: None,
            table: None,
            backup: None,
        })
    }

    fn publish_table(&mut self, name: &str, value: Option<String>, action: &str) -> io::Result<()> {
        let mut before = self.head.values();
        if let Some(source) = self.source {
            before.extend(source.values());
        }
        let mut after = before.clone();
        after.insert(name.into(), value);
        if let Some((name, id)) = self.backup.take() {
            before.insert(name.clone(), None);
            after.insert(name, Some(id.to_string()));
        }
        self.table
            .take()
            .ok_or_else(changed)?
            .commit(&before, &after, action)
    }

    pub fn switch(&mut self, target: &str) -> io::Result<()> {
        validate(target)?;
        let source = self
            .source
            .filter(|s| s.target() == target)
            .ok_or_else(changed)?;
        if self.table.is_some() {
            return self.publish_table("HEAD", Some(format!("ref: {target}")), "switch");
        }
        let logs = self.logs.as_ref().ok_or_else(changed)?;
        let from = self.head.target().trim_start_matches("refs/heads/");
        let to = target.trim_start_matches("refs/heads/");
        let message = format!("checkout: moving from {from} to {to}");
        self.locks[0].publish(format!("ref: {target}"))?;
        logs.append(self.head.id, source.id, &message, true)
    }

    pub fn advance(&mut self, id: ObjectId) -> io::Result<()> {
        self.repo.hash_kind().check(id)?;
        if self.table.is_some() {
            return self.publish_table(
                self.head.target(),
                Some(id.to_string()),
                if self.source.is_some() {
                    "merge"
                } else {
                    "advance"
                },
            );
        }
        let logs = self.logs.as_ref().ok_or_else(changed)?;
        let message = if self.source.is_some() {
            "cogit: merge"
        } else {
            "cogit: advance"
        };
        self.locks[self.head.chain.len() - 1].publish(id)?;
        logs.append(self.head.id, Some(id), message, false)
    }

    /// Establish a durable name before changing the index or the branch tip.
    /// Repeating an edit of the same commit can reuse its exact backup only.
    pub fn back_up_tip(&mut self, repo: &Repository, head: &ResolvedRef) -> io::Result<()> {
        let old = self.repo.hash_kind().check(head.local_tip()?)?;
        check_counterpart(repo, head.target())?;
        let name = format!("refs/cogit/backup/{old}");
        if self.table.is_some() {
            // In the table backend the backup and the rewrite become durable
            // together, or the original tip remains reachable.
            let backup = repo.resolve_ref(&name)?;
            if backup.target() != name || backup.id.is_some_and(|id| id != old) {
                return Err(invalid("unexpected backup ref"));
            }
            if backup.id.is_none() {
                self.backup = Some((name, old));
            }
            return Ok(());
        }
        check_unlocked(repo, "packed-refs")?;
        check_unlocked(repo, "packed-refs.new")?;
        Packed::read(repo)?.lookup(&name)?;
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

    /// Undo the first save. Keep symbolic HEAD, remove both target representations.
    pub fn make_unborn(&mut self) -> io::Result<()> {
        self.head.local_tip()?;
        let name = self.head.target();
        if self.table.is_some() {
            return self.publish_table(name, None, "unsave");
        }
        let mut removal = Removal::prepare(self.repo, std::iter::once(name))?;
        let logs = self.logs.as_ref().ok_or_else(changed)?;
        removal.publish()?;
        self.locks[self.head.chain.len() - 1].remove()?;
        logs.append(self.head.id, None, "cogit: unsave", false)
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
        validate(name)?;
        Self::acquire_path(repo, name)
    }

    fn acquire_path(repo: &Repository, name: &'a str) -> io::Result<Self> {
        Self::lock_path(repo, name, true)
    }

    fn lock_path(repo: &Repository, name: &'a str, create_parents: bool) -> io::Result<Self> {
        let (dir, leaf) = path_parent(repo, name, create_parents)?;
        Self::lock_in(dir, leaf, name)
    }

    fn lock_in(dir: File, leaf: &'a str, name: &str) -> io::Result<Self> {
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

    fn owns_lock(&self) -> io::Result<bool> {
        self.matches(&self.file, &self.lock)
    }

    fn matches(&self, file: &File, name: &str) -> io::Result<bool> {
        let held = rustix::fs::fstat(file)?;
        let visible = rustix::fs::statat(&self.dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        Ok(held.st_dev == visible.st_dev && held.st_ino == visible.st_ino && held.st_nlink == 1)
    }

    fn publish(&mut self, value: impl std::fmt::Display) -> io::Result<()> {
        writeln!(self.file, "{value}")?;
        self.commit()
    }

    fn remove(&self) -> io::Result<()> {
        match unlinkat(&self.dir, self.leaf, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => Ok(()), // packed-only tip
            Err(e) => Err(e.into()),
        }
    }

    fn commit(&mut self) -> io::Result<()> {
        self.file.sync_all()?;
        renameat(&self.dir, self.lock.as_str(), &self.dir, self.leaf)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for RefLock<'_> {
    fn drop(&mut self) {
        if !self.published && self.owns_lock().unwrap_or(false) {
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
