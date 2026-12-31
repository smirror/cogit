//! tables.list is the sole commit point. Never scan for unlisted tables or
//! steal a stale lock. Readers can retry if a native compaction raced them.
use super::*;
use std::hash::{BuildHasher, RandomState};
use std::os::unix::fs::MetadataExt;

const LIST: &str = "reftable/tables.list";
const LIST_LIMIT: usize = 64 * 1024;
const STACK_LIMIT: usize = 64 * 1024 * 1024;
const DECODE_LIMIT: usize = 128 * 1024 * 1024;

fn read(repo: &Repository, path: &str, limit: usize) -> io::Result<Vec<u8>> {
    let file = regular(repo, path)?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(invalid("oversized reftable stack"));
    }
    Ok(bytes)
}

fn list(repo: &Repository) -> io::Result<String> {
    let names = String::from_utf8(read(repo, LIST, LIST_LIMIT)?)
        .map_err(|_| invalid("invalid tables.list"))?;
    if !names.ends_with('\n') || names.contains('\r') {
        return Err(invalid("empty or truncated tables.list"));
    }
    Ok(names)
}

pub(crate) fn manifest(repo: &Repository) -> io::Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    for name in list(repo)?.lines() {
        range(name)?;
        if !files.insert(name.to_owned()) {
            return Err(changed());
        }
    }
    Ok(files)
}

fn range(name: &str) -> io::Result<(u64, u64)> {
    let bad = || invalid("invalid reftable filename in tables.list");
    let mut parts = name.strip_suffix(".ref").ok_or_else(bad)?.split('-');
    let mut number = || {
        let value = parts
            .next()
            .and_then(|v| v.strip_prefix("0x"))
            .ok_or_else(bad)?;
        if !(12..=16).contains(&value.len()) || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(bad());
        }
        u64::from_str_radix(value, 16).map_err(|_| bad())
    };
    let bounds = (number()?, number()?);
    let suffix = parts.next().ok_or_else(bad)?;
    if parts.next().is_some() || suffix.len() != 8 || !suffix.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(bad());
    }
    Ok(bounds)
}

pub(super) struct Stack {
    names: String,
    bytes: Vec<Vec<u8>>,
    pub records: Records,
    pub min: u64,
    pub max: u64,
}

impl Stack {
    fn empty(hash: HashKind) -> Self {
        Self {
            names: String::new(),
            bytes: Vec::new(),
            records: Records::new(hash),
            min: 0,
            max: 0,
        }
    }

    pub fn read(repo: &Repository) -> io::Result<Self> {
        let names = list(repo)?;
        let mut stack = Self::empty(repo.hash_kind());
        let mut budget = DECODE_LIMIT;
        let mut remaining = STACK_LIMIT;
        for name in names.lines() {
            let (min, max) = range(name)?;
            if min <= stack.max {
                return Err(invalid("unordered or overlapping reftable stack"));
            }
            let bytes = read(repo, &format!("reftable/{name}"), remaining)?;
            remaining -= bytes.len();
            if codec::decode(&bytes, &mut stack.records, &mut budget)? != (min, max) {
                return Err(invalid("reftable update range mismatch"));
            }
            if stack.bytes.is_empty() {
                stack.min = min;
            }
            stack.max = max;
            stack.bytes.push(bytes);
        }
        stack.names = names;
        stack.records.finish_snapshot()?;
        if list(repo)? != stack.names {
            return Err(changed());
        }
        Ok(stack)
    }

    fn recheck(&self, repo: &Repository) -> io::Result<()> {
        if self.names.is_empty() {
            return match fs::symlink_metadata(repo.git_dir().join(LIST)) {
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                _ => Err(changed()),
            };
        }
        if !repo.reftable()? || list(repo)? != self.names {
            return Err(changed());
        }
        for (name, bytes) in self.names.lines().zip(&self.bytes) {
            if read(repo, &format!("reftable/{name}"), bytes.len())? != *bytes {
                return Err(changed());
            }
        }
        Ok(())
    }
}

// Native compactors use the existence of each .ref.lock as the exclusion
// signal. Keep these locks until retirement, but not two descriptors per
// layer. A cookie distinguishes replacement locks even after inode reuse.
struct TableLock<'a> {
    dir: &'a File,
    name: String,
    identity: (u64, u64),
    cookie: [u8; 8],
}

impl<'a> TableLock<'a> {
    fn acquire(dir: &'a File, leaf: &str) -> io::Result<Self> {
        let mut lock = RefLock::lock_in(dir.try_clone()?, leaf, leaf)?;
        let cookie = RandomState::new().hash_one(leaf).to_ne_bytes();
        lock.file.write_all(&cookie)?;
        let meta = lock.file.metadata()?;
        let guard = Self {
            dir,
            name: lock.lock.clone(),
            identity: (meta.dev(), meta.ino()),
            cookie,
        };
        lock.published = true; // Transfer cleanup to the descriptor-free guard.
        Ok(guard)
    }

    fn owns_lock(&self) -> io::Result<bool> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let mut file = File::from(openat(self.dir, self.name.as_str(), flags, Mode::empty())?);
        let meta = file.metadata()?;
        if !meta.is_file() || (meta.dev(), meta.ino()) != self.identity || meta.len() != 8 {
            return Ok(false);
        }
        let mut cookie = [0; 8];
        file.read_exact(&mut cookie)?;
        let visible = rustix::fs::statat(self.dir, self.name.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
        let held = rustix::fs::fstat(&file)?;
        Ok(cookie == self.cookie
            && held.st_dev == visible.st_dev
            && held.st_ino == visible.st_ino
            && held.st_nlink == 1)
    }
}

impl Drop for TableLock<'_> {
    fn drop(&mut self) {
        if self.owns_lock().unwrap_or(false) {
            let _ = unlinkat(self.dir, self.name.as_str(), AtFlags::empty());
        }
    }
}

pub(in crate::refs) struct Writer<'a> {
    pub(super) repo: &'a Repository,
    pub(super) base: Stack,
    lock: RefLock<'static>,
}

impl<'a> Writer<'a> {
    pub fn acquire(repo: &'a Repository) -> io::Result<Self> {
        if !repo.reftable()? {
            return Err(invalid("operation requires reftable storage"));
        }
        let lock = RefLock::lock_path(repo, LIST, false)?;
        let base = Stack::read(repo)?;
        Ok(Self { repo, base, lock })
    }

    pub fn compact(self) -> io::Result<()> {
        // The footer CRC does not cover payloads. Do not retire the source
        // stack if a live direct tip is unreadable or its peel hint disagrees.
        let mut checked = BTreeMap::new();
        for (name, (_, value)) in &self.base.records.refs {
            let Some(Value::Direct(id, peeled)) = value else {
                continue;
            };
            if let std::collections::btree_map::Entry::Vacant(entry) = checked.entry(*id) {
                let object = self.repo.objects().read(id)?;
                let is_commit = matches!(object, Object::Commit(_));
                entry.insert((is_commit, self.repo.peel(*id, object)?.0));
            }
            let (commit, actual) = checked[id];
            if ((name == "HEAD" || name.starts_with("refs/heads/")) && !commit)
                || peeled.is_some_and(|p| p != actual)
            {
                return Err(invalid("invalid reftable tip or peel cache"));
            }
        }
        let data = codec::encode(&self.base.records, self.base.min, self.base.max)?;
        let (min, max) = (self.base.min, self.base.max);
        self.publish(data, min, max, true)
    }

    // Sync the new immutable file and its directory before committing the
    // manifest. A failure before rename leaves only an ignorable orphan. A
    // failure after rename never retires old data before the directory sync.
    pub(super) fn publish(
        self,
        bytes: Vec<u8>,
        min: u64,
        max: u64,
        compact: bool,
    ) -> io::Result<()> {
        self.publish_checked(bytes, min, max, compact, |_| Ok(()))
    }

    pub(super) fn publish_checked(
        mut self,
        bytes: Vec<u8>,
        min: u64,
        max: u64,
        compact: bool,
        recheck_inventory: impl FnOnce(&str) -> io::Result<()>,
    ) -> io::Result<()> {
        let repo = self.repo;
        let lock = &mut self.lock;
        if !lock.owns_lock()? || lock.file.metadata()?.len() != 0 {
            return Err(changed());
        }
        let mut names = if compact {
            String::new()
        } else {
            self.base.names.clone()
        };
        let suffix = RandomState::new().hash_one((min, max)) as u32;
        let name = format!("0x{min:012x}-0x{max:012x}-{suffix:08x}.ref");
        names.push_str(&name);
        names.push('\n');
        if names.len() > LIST_LIMIT || bytes.len() > STACK_LIMIT {
            return Err(invalid("reftable stack too large; compact first"));
        }
        // Don't publish a stack we cannot read back, including decode limits.
        let mut budget = DECODE_LIMIT;
        let mut remaining = STACK_LIMIT;
        let mut verify = Records::new(repo.hash_kind());
        if !compact {
            for raw in &self.base.bytes {
                remaining -= raw.len();
                codec::decode(raw, &mut verify, &mut budget)?;
            }
        }
        if bytes.len() > remaining || codec::decode(&bytes, &mut verify, &mut budget)? != (min, max)
        {
            return Err(invalid("invalid or oversized reftable output"));
        }
        verify.finish_snapshot()?;
        // Native Git may be compacting with only the individual table locks.
        let dir = lock.dir.try_clone()?;
        let retiring = self
            .base
            .names
            .lines()
            .filter(|_| compact)
            .map(|leaf| TableLock::acquire(&dir, leaf))
            .collect::<io::Result<Vec<_>>>()?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut file = File::from(openat(
            &lock.dir,
            name.as_str(),
            flags,
            Mode::from_raw_mode(0o666),
        )?);
        file.write_all(&bytes)?;
        file.sync_all()?;
        lock.dir.sync_all()?;
        lock.file.write_all(names.as_bytes())?;
        lock.file.sync_all()?;
        recheck_inventory(&name)?;
        let current = fs::symlink_metadata(repo.git_dir().join("reftable"))?;
        let held = lock.dir.metadata()?;
        if (held.dev(), held.ino()) != (current.dev(), current.ino())
            || !lock.matches(&file, &name)?
            || read(repo, &format!("reftable/{name}"), bytes.len())? != bytes
            || !lock.owns_lock()?
            || read(repo, "reftable/tables.list.lock", LIST_LIMIT)? != names.as_bytes()
        {
            return Err(changed());
        }
        self.base.recheck(repo)?;
        for guard in &retiring {
            if !guard.owns_lock()? {
                return Err(changed());
            }
        }
        if !lock.owns_lock()? {
            return Err(changed());
        }
        lock.commit()?;
        lock.dir.sync_all()?;
        for ((guard, leaf), raw) in retiring
            .iter()
            .zip(self.base.names.lines())
            .zip(&self.base.bytes)
        {
            if read(repo, &format!("reftable/{leaf}"), raw.len())? == *raw && guard.owns_lock()? {
                unlinkat(&dir, leaf, AtFlags::empty())?;
            }
        }
        if compact {
            lock.dir.sync_all()?;
        }
        Ok(())
    }
}

pub(crate) fn init(repo: &Repository) -> io::Result<()> {
    let lock = RefLock::lock_path(repo, LIST, false)?;
    let writer = Writer {
        repo,
        base: Stack::empty(repo.hash_kind()),
        lock,
    };
    let mut records = Records::new(repo.hash_kind());
    records.refs.insert(
        "HEAD".into(),
        (1, Some(Value::Symbolic("refs/heads/main".into()))),
    );
    writer.publish(codec::encode(&records, 1, 1)?, 1, 1, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::RefFormat;

    #[test]
    fn displaced_table_lock_blocks_publication_and_is_not_removed() {
        let root = tempfile::tempdir().unwrap();
        let (repo, _) =
            Repository::init_with_format(root.path(), Some(RefFormat::Reftable)).unwrap();
        let writer = Writer::acquire(&repo).unwrap();
        let base = &writer.base;
        let names = base.names.clone();
        let lock = repo
            .git_dir()
            .join(format!("reftable/{}.lock", names.trim_end()));
        let (min, max) = (base.min, base.max);
        let bytes = codec::encode(&base.records, min, max).unwrap();
        let result = writer.publish_checked(bytes, min, max, true, |_| {
            fs::remove_file(&lock)?;
            fs::write(&lock, b"replaced")
        });
        assert!(result.is_err());
        assert_eq!(fs::read(lock).unwrap(), b"replaced");
        assert_eq!(Stack::read(&repo).unwrap().names, names);
    }

    #[test]
    fn recheck_before_rename_rejects_stale_input_and_displaced_lock() {
        let root = tempfile::tempdir().unwrap();
        let (repo, _) =
            Repository::init_with_format(root.path(), Some(RefFormat::Reftable)).unwrap();
        let list = repo.git_dir().join(LIST);
        let lock = list.with_extension("list.lock");
        let original = fs::read_to_string(&list).unwrap();
        let path = list.parent().unwrap().join(original.trim_end());
        let bytes = fs::read(&path).unwrap();

        let acquired = Writer::acquire(&repo).unwrap();
        fs::write(&list, "replacement\n").unwrap();
        assert!(acquired.compact().is_err());
        assert_eq!(fs::read(&list).unwrap(), b"replacement\n");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!lock.exists());
        fs::write(&list, &original).unwrap();

        let acquired = Writer::acquire(&repo).unwrap();
        fs::write(&path, "changed").unwrap();
        assert!(acquired.compact().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"changed");
        fs::write(&path, &bytes).unwrap();

        let acquired = Writer::acquire(&repo).unwrap();
        fs::remove_file(&lock).unwrap();
        fs::write(&lock, b"foreign").unwrap();
        assert!(acquired.compact().is_err());
        assert_eq!(fs::read(&lock).unwrap(), b"foreign");
        assert_eq!(fs::read_to_string(&list).unwrap(), original);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(
            repo.resolve_ref("HEAD").unwrap().target(),
            "refs/heads/main"
        );
    }
}
