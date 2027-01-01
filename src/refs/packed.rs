//! A packed file is one snapshot, not a second namespace. Never prune a
//! loose tip before its replacement is visible, or expose a shadow on delete.
use super::*;
use crate::object::store::Stamp;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

const PATH: &str = "packed-refs";
const LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Debug, Default)]
pub(super) struct Packed(BTreeMap<String, (ObjectId, Option<ObjectId>)>);

fn oid(hash: HashKind, raw: &str) -> io::Result<ObjectId> {
    let id = hash
        .parse(raw)
        .map_err(|_| invalid("invalid packed-refs ID"))?;
    if id.is_zero() || raw != id.to_string() {
        return Err(invalid("invalid packed-refs ID"));
    }
    Ok(id)
}

fn conflict() -> io::Error {
    invalid("conflicting ref names (case or file/directory collision)")
}

fn check_names<'a>(names: impl Iterator<Item = &'a String>) -> io::Result<()> {
    let mut seen = BTreeSet::new();
    for name in names {
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(conflict());
        }
    }
    for name in &seen {
        if name
            .match_indices('/')
            .any(|(i, _)| seen.contains(&name[..i]))
        {
            return Err(conflict());
        }
    }
    Ok(())
}

/// The last decoded version. Every lookup still opens the current file: a
/// concurrent repack must not expose an older tip than the loose one it pruned.
#[derive(Debug, Default)]
pub(crate) struct Cache(Mutex<Option<(Stamp, Arc<Packed>)>>);

impl Cache {
    pub(super) fn read(&self, repo: &Repository) -> io::Result<Arc<Packed>> {
        let Some(file) = open_packed(repo)? else {
            return Ok(Arc::default());
        };
        let stamp = Stamp::of(&file.metadata()?);
        let settled = stamp.settled();
        let mut cached = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((old, packed)) = &*cached {
            if *old == stamp {
                return Ok(Arc::clone(packed));
            }
        }
        let packed = Arc::new(Packed::parse(repo, file)?);
        *cached = settled.then(|| (stamp, Arc::clone(&packed)));
        Ok(packed)
    }
}

fn open_packed(repo: &Repository) -> io::Result<Option<File>> {
    match regular(repo, PATH) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

impl Packed {
    pub(super) fn read(repo: &Repository) -> io::Result<Self> {
        match open_packed(repo)? {
            Some(file) => Self::parse(repo, file),
            None => Ok(Self::default()),
        }
    }

    fn parse(repo: &Repository, file: File) -> io::Result<Self> {
        let mut data = String::new();
        file.take(LIMIT + 1).read_to_string(&mut data)?;
        if data.len() as u64 > LIMIT || !data.ends_with('\n') || data.contains('\r') {
            return Err(invalid("oversized or incomplete packed-refs"));
        }
        let hash = repo.hash_kind();
        let mut entries = BTreeMap::new();
        let mut lines = data.lines().peekable();
        let mut sorted = false;
        if let Some(header) = lines.next_if(|l| l.starts_with('#')) {
            let traits = header
                .strip_prefix("# pack-refs with:")
                .ok_or_else(|| invalid("invalid packed-refs header"))?;
            for flag in traits.split_ascii_whitespace() {
                match flag {
                    "peeled" | "fully-peeled" => (),
                    "sorted" => sorted = true,
                    _ => return Err(invalid("unsupported packed-refs header")),
                }
            }
        }
        while let Some(line) = lines.next() {
            let (id, name) = line
                .split_once(' ')
                .ok_or_else(|| invalid("invalid packed-refs record"))?;
            validate(name)?;
            if name == "HEAD"
                || (sorted
                    && entries
                        .last_key_value()
                        .is_some_and(|(prev, _): (&String, _)| prev.as_str() >= name))
            {
                return Err(invalid("unexpected or unsorted packed-refs name"));
            }
            let peeled = lines
                .next_if(|l| l.starts_with('^'))
                .map(|l| oid(hash, &l[1..]))
                .transpose()?;
            if entries
                .insert(name.into(), (oid(hash, id)?, peeled))
                .is_some()
            {
                return Err(invalid("duplicate packed-refs entry"));
            }
        }
        check_names(entries.keys())?;
        Ok(Self(entries))
    }

    pub(super) fn lookup(&self, name: &str) -> io::Result<Option<String>> {
        if name == "HEAD" {
            return Ok(None);
        }
        if let Some((id, _)) = self.0.get(name) {
            return Ok(Some(id.to_string()));
        }
        // Do not create a directory over a packed parent (or the inverse).
        let lower = name.to_ascii_lowercase();
        let prefix = format!("{lower}/");
        for other in self.0.keys() {
            let other = other.to_ascii_lowercase();
            if other == lower
                || other.starts_with(&prefix)
                || prefix.starts_with(&format!("{other}/"))
            {
                return Err(conflict());
            }
        }
        Ok(None)
    }

    // Keep packed-refs.lock even after rename, until the last loose unlink.
    // Otherwise Git could repack a still-visible loose tip in that window.
    fn stage(&self, repo: &Repository, fully_peeled: bool) -> io::Result<RefLock<'static>> {
        let mut lock = RefLock::acquire_path(repo, "packed-refs.new")?;
        lock.leaf = PATH;
        let mut data = if fully_peeled {
            String::from("# pack-refs with: peeled fully-peeled sorted \n")
        } else {
            String::from("# pack-refs with: sorted \n")
        };
        use std::fmt::Write;
        for (name, (id, peeled)) in &self.0 {
            writeln!(data, "{id} {name}").unwrap();
            if let Some(id) = peeled {
                writeln!(data, "^{id}").unwrap();
            }
            if data.len() as u64 > LIMIT {
                return Err(invalid("oversized packed-refs"));
            }
        }
        lock.file.write_all(data.as_bytes())?;
        Ok(lock)
    }
}

/// A deletion may have to remove *both* representations. Hold the packed
/// lock even for a loose-only deletion, so a concurrent repack cannot revive it.
pub(super) struct Removal {
    _guard: RefLock<'static>,
    staged: Option<RefLock<'static>>,
}

impl Removal {
    pub(super) fn prepare<'a>(
        repo: &Repository,
        names: impl Iterator<Item = &'a str>,
    ) -> io::Result<Self> {
        let guard = RefLock::acquire_path(repo, PATH)?;
        let mut packed = Packed::read(repo)?;
        let mut rewrite = false;
        for name in names {
            rewrite |= packed.0.remove(name).is_some();
        }
        let staged = rewrite.then(|| packed.stage(repo, false)).transpose()?;
        Ok(Self {
            _guard: guard,
            staged,
        })
    }

    pub(super) fn publish(&mut self) -> io::Result<()> {
        if let Some(mut lock) = self.staged.take() {
            lock.commit()?;
        }
        Ok(())
    }
}

impl Repository {
    /// Include packed-only names; a loose file masks an exact packed match.
    pub fn ref_names(&self, namespace: &str) -> io::Result<Vec<String>> {
        if !matches!(namespace, "refs" | "refs/heads" | "refs/tags") {
            return Err(invalid("unknown ref namespace"));
        }
        let prefix = format!("{namespace}/");
        if self.reftable()? {
            return reftable::names(self, &prefix);
        }
        let mut names: BTreeSet<_> = Packed::read(self)?
            .0
            .into_keys()
            .filter(|n| n.starts_with(&prefix))
            .collect();
        let mut pending = vec![namespace.to_owned()];
        while let Some(dir) = pending.pop() {
            let path = self.git_dir().join(&dir);
            if !fs::symlink_metadata(&path)?.is_dir() {
                return Err(invalid("invalid ref directory"));
            }
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| invalid("non-UTF8 ref name"))?;
                if name.ends_with(".lock") {
                    continue;
                }
                let full = format!("{dir}/{name}");
                if entry.file_type()?.is_dir() {
                    if names.contains(&full) {
                        return Err(conflict());
                    }
                    pending.push(full);
                } else {
                    self.resolve_ref(&full)?;
                    names.insert(full);
                }
            }
        }
        check_names(names.iter())?;
        Ok(names.into_iter().collect())
    }

    // A new loose name must not invalidate enumeration on the next GC,
    // even on a case-sensitive filesystem or with a reftable backend.
    pub(crate) fn check_ref_slot(&self, name: &str) -> io::Result<()> {
        let mut names = self.ref_names("refs")?;
        if !names.iter().any(|candidate| candidate == name) {
            names.push(name.to_owned());
        }
        check_names(names.iter())
    }

    /// Like Git's pack-refs --all: symbolic names stay loose. Recompute the
    /// optional peel cache from verified objects rather than trusting hints.
    pub fn pack_refs(&self) -> io::Result<()> {
        let _guard = crate::workspace::guard(self, false)?;
        if self.reftable()? {
            return reftable::Writer::acquire(self)?.compact();
        }
        let _head_lock = RefLock::acquire(self, "HEAD")?;
        let head = self.resolve_ref("HEAD")?;
        let _packed_lock = RefLock::acquire_path(self, PATH)?;
        let mut packed = Packed::read(self)?;
        let mut prune = Vec::new();
        for name in self.ref_names("refs")? {
            let id = match read_loose(self, &name) {
                Ok(line) if line.starts_with("ref: ") => {
                    packed.0.remove(&name);
                    continue;
                }
                Ok(line) => {
                    let id = oid(self.hash_kind(), &line)?;
                    check_unlocked(self, &name)?;
                    prune.push((name.clone(), line));
                    id
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    packed.0.get(&name).ok_or_else(changed)?.0
                }
                Err(e) => return Err(e),
            };
            let obj = self.objects().read(&id)?;
            if name.starts_with("refs/heads/") && !matches!(obj, Object::Commit(_)) {
                return Err(invalid("expected a commit"));
            }
            let (peeled, _) = self.peel(id, obj)?;
            packed
                .0
                .insert(name, (id, (id != peeled).then_some(peeled)));
        }
        // HEAD is outside refs/, so the directory walk cannot validate it.
        // Its terminal name must still resolve after all loose tips are pruned.
        if head.target() != "HEAD"
            && packed.lookup(head.target())? != head.id.map(|id| id.to_string())
        {
            return Err(invalid("packing would change the target of HEAD"));
        }
        packed.stage(self, true)?.commit()?;
        // One ref lock at a time: this also works beyond the process FD limit.
        for (name, expected) in prune {
            let lock = RefLock::acquire(self, &name)?;
            if read_loose(self, &name)? != expected {
                return Err(changed());
            }
            unlinkat(&lock.dir, lock.leaf, AtFlags::empty())?;
        }
        Ok(())
    }
}
