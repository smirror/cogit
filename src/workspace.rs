//! Worktree transactions are recoverable, not atomic across multiple paths.
//! Lock order: repository directory, index, HEAD chain, source branch.
use crate::index::{self, invalid, IndexLock, Snapshot, Tracked};
use crate::object::HashKind;
use crate::object::ObjectId;
use crate::refs::{LockedHead, ResolvedRef};
use crate::repository::Repository;
use crate::{snapshot, work};
use rustix::fs::{flock, FlockOperation};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;

mod operations;
mod spelling;
pub(crate) use operations::convert::copy as copy_operations;
use operations::Details;
pub use operations::{context, replay, shelve, unshelve};

const JOURNAL: &str = "worktree-recovery";
const RECOVER: &str = "unfinished worktree update; inspect your files and run cogit recover";

/// A clean stage-zero index does not mean that a native merge is finished.
/// MERGE_HEAD still supplies the additional parents for Git's eventual commit.
pub fn git_merge_pending(repo: &Repository) -> io::Result<bool> {
    match fs::symlink_metadata(repo.git_dir().join("MERGE_HEAD")) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// `flock` belongs to the open file description. A concurrent fork can keep
/// it alive after close, even with CLOEXEC, until the child finally execs.
/// Unlock at the transaction boundary, not at the last incidental close.
#[derive(Debug)]
pub struct Guard(File);

impl std::ops::Deref for Guard {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

pub fn guard(repo: &Repository, recovering: bool) -> io::Result<Guard> {
    guard_inner(repo, recovering, None)
}

/// Allows the conflict handler to inspect physical stages before opening a workspace.
pub fn merge_guard(repo: &Repository) -> io::Result<Guard> {
    guard_inner(repo, false, Some("merge-state"))
}

fn guard_inner(repo: &Repository, recovering: bool, resuming: Option<&str>) -> io::Result<Guard> {
    let dir = File::open(repo.git_dir())?;
    flock(&dir, FlockOperation::NonBlockingLockExclusive)
        .map_err(|e| io::Error::other(format!("workspace busy; retry later: {e}")))?;
    let guard = Guard(dir);
    match fs::symlink_metadata(repo.git_dir().join(work::CAPTURE)) {
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e),
        Ok(_) => {
            return Err(invalid(
                "move .cogit/worktree-capture aside and inspect it before recovery",
            ))
        }
    }
    if git_merge_pending(repo)? {
        return Err(invalid(
            "unfinished Git merge (MERGE_HEAD); finish or abort it with Git using --git-dir=.cogit --work-tree=.",
        ));
    }
    if !recovering {
        for state in ["merge-state", "replay-state"] {
            if resuming == Some(state) {
                continue;
            }
            match fs::symlink_metadata(repo.git_dir().join(state)) {
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(e),
                Ok(_) => {
                    return Err(invalid(if state == "merge-state" {
                        "unfinished merge; inspect 'cogit ls-files -u' and 'cogit merge --help' before --continue or --abort"
                    } else {
                        "unfinished cherry-pick or rebase; review the command you started before --continue or --abort"
                    }))
                }
            }
        }
        for journal in [JOURNAL, index::sparse::JOURNAL] {
            match fs::symlink_metadata(repo.git_dir().join(journal)) {
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(e),
                Ok(_) => return Err(invalid(RECOVER)),
            }
        }
    }
    Ok(guard)
}

pub struct Workspace<'a> {
    repo: &'a Repository,
    _guard: Guard,
    lock: IndexLock<'a>,
    pub head: ResolvedRef,
    pub index: Snapshot,
}

pub enum Movement<'a> {
    Stay,
    Switch(&'a ResolvedRef),
    Advance(ObjectId, &'a ResolvedRef),
    Save(ObjectId),
    Rewrite(Option<ObjectId>),
}

impl<'a> Workspace<'a> {
    pub fn begin(repo: &'a Repository) -> io::Result<Self> {
        Self::open(repo, false)
    }

    /// Only the sequencer can resume while its conflict record exists.
    pub fn resume_replay(repo: &'a Repository) -> io::Result<Self> {
        Self::open(repo, true)
    }

    /// Forget private replay progress only while the original checkout and
    /// branch are stable. This path never restores files or moves a ref.
    pub fn discard_replay(self) -> io::Result<()> {
        let _refs = LockedHead::acquire_recovery(self.repo, &self.head, None)?;
        self.ensure_clean()?;
        fs::remove_file(self.repo.git_dir().join("replay-state"))
    }

    fn open(repo: &'a Repository, resuming: bool) -> io::Result<Self> {
        let guard = guard_inner(repo, false, resuming.then_some("replay-state"))?;
        Self::guarded(repo, guard)
    }

    /// Release the stage-zero index lock, but keep writers excluded while
    /// the conflict handler replaces physical index stages.
    pub fn into_merge_guard(self) -> Guard {
        self._guard
    }

    /// With the merge record still blocking writers, the caller has just
    /// restored stage zero. Acquire the index lock for final publication.
    pub fn resume_merge(repo: &'a Repository) -> io::Result<Self> {
        Self::guarded(repo, merge_guard(repo)?)
    }

    fn guarded(repo: &'a Repository, guard: Guard) -> io::Result<Self> {
        let lock = IndexLock::acquire(repo)?;
        Ok(Self {
            repo,
            _guard: guard,
            lock,
            head: repo.resolve_ref("HEAD")?,
            index: index::read_for_update(repo)?,
        })
    }

    pub fn ensure_clean(&self) -> io::Result<()> {
        if snapshot::from_tip(self.repo, self.head.id)? != self.index {
            return Err(invalid(
                "pending changes; save them before switching or merging",
            ));
        }
        for (path, item) in &self.index {
            if current(self.repo, path)? != Some(*item) {
                return Err(invalid(format!(
                    "modified tracked path {:?}; save your changes first",
                    String::from_utf8_lossy(path)
                )));
            }
        }
        Ok(())
    }

    pub fn checkout(self, movement: Movement<'_>) -> io::Result<()> {
        self.ensure_clean()?;
        let id = match movement {
            Movement::Advance(id, _) => id,
            Movement::Switch(branch) => {
                branch.id.ok_or_else(|| invalid("branch does not exist"))?
            }
            Movement::Stay | Movement::Save(_) | Movement::Rewrite(_) => {
                return Err(invalid("checkout needs a destination"))
            }
        };
        let action = if matches!(movement, Movement::Switch(_)) {
            "switch"
        } else {
            "merge"
        };
        self.materialize(id, movement, action)
    }

    /// Replay publishes the complete series once, using the same journal as
    /// checkout and the same backup rule as a local history edit.
    pub fn replay_checkout(self, id: ObjectId, action: &str) -> io::Result<()> {
        self.ensure_clean()?;
        self.materialize(id, Movement::Rewrite(Some(id)), action)
    }

    fn materialize(self, id: ObjectId, movement: Movement<'_>, action: &str) -> io::Result<()> {
        let next = snapshot::from_commit(self.repo, id)?;
        let from = self
            .index
            .iter()
            .filter(|(p, v)| next.get(*p) != Some(v))
            .map(|(p, v)| (p.clone(), *v))
            .collect();
        let to = next
            .iter()
            .filter(|(p, v)| self.index.get(*p) != Some(v))
            .map(|(p, v)| (p.clone(), *v))
            .collect();
        self.apply(next, from, to, movement, action)
    }

    pub(crate) fn stage(self, next: Snapshot, action: &str) -> io::Result<()> {
        if next == self.index {
            return Ok(());
        }
        self.apply(
            next,
            Snapshot::new(),
            Snapshot::new(),
            Movement::Stay,
            action,
        )
    }

    /// For explicit indexed files, prepare immutable objects without holding
    /// writer locks. Directory selections, index-only and whole-worktree saves
    /// keep the original serialized path: rereading every file would cost more.
    pub fn prepare_and_save(
        self,
        selected: &[Vec<u8>],
        prepare: impl FnOnce(&ResolvedRef, &Snapshot) -> io::Result<(ObjectId, Snapshot)>,
    ) -> io::Result<ObjectId> {
        let (ws, id, next) =
            if selected.is_empty() || !selected.iter().all(|p| self.index.contains_key(p)) {
                let (id, next) = prepare(&self.head, &self.index)?;
                (self, id, next)
            } else {
                let Self {
                    repo,
                    _guard,
                    lock,
                    head,
                    index,
                } = self;
                drop(lock);
                drop(_guard);
                let (id, next) = prepare(&head, &index)?;
                let ws = Self::begin(repo)?;
                if head != ws.head || index != ws.index {
                    return Err(invalid(
                        "HEAD or index changed during save; review cogit status and retry",
                    ));
                }
                for path in selected {
                    if current(repo, path)?.as_ref() != next.get(path) {
                        return Err(invalid(format!(
                            "selected file {:?} changed during save; review cogit diff and retry",
                            std::ffi::OsStr::from_bytes(path)
                        )));
                    }
                }
                (ws, id, next)
            };
        // apply locks and rechecks the entire ref chain and the index again.
        ws.save(id, next)?;
        Ok(id)
    }

    /// Publish the new index and HEAD together using the checkout recovery journal.
    /// No worktree path is part of the write set, including for partial saves.
    pub fn save(self, id: ObjectId, next: Snapshot) -> io::Result<()> {
        self.apply(
            next,
            Snapshot::new(),
            Snapshot::new(),
            Movement::Save(id),
            "save",
        )
    }

    /// Replace the local tip or return to an unborn branch, without rewriting files.
    pub fn rewrite(self, id: Option<ObjectId>, next: Snapshot, action: &str) -> io::Result<()> {
        self.apply(
            next,
            Snapshot::new(),
            Snapshot::new(),
            Movement::Rewrite(id),
            action,
        )
    }

    /// Only `from` paths may be removed. All previous content, including an
    /// explicitly selected restore preimage, must already exist in the store.
    pub(crate) fn apply(
        self,
        next: Snapshot,
        from: Snapshot,
        to: Snapshot,
        movement: Movement<'_>,
        action: &str,
    ) -> io::Result<()> {
        let repo = self.repo;
        // A wrong-width tip must not reach a backup, journal or index rename.
        match movement {
            Movement::Save(id) | Movement::Rewrite(Some(id)) | Movement::Advance(id, _) => {
                repo.hash_kind().check(id)?;
            }
            _ => {}
        }
        let before = tip(&self.head);
        let (after, source) = match movement {
            Movement::Stay => (before.clone(), None),
            Movement::Save(id) | Movement::Rewrite(Some(id)) => {
                (format!("{} {id}", self.head.target()), None)
            }
            Movement::Rewrite(None) => (format!("{} ", self.head.target()), None),
            Movement::Switch(other) => (tip(other), Some(other)),
            Movement::Advance(id, other) => (format!("{} {id}", self.head.target()), Some(other)),
        };
        let mut refs = LockedHead::acquire_for_movement(repo, &self.head, source, &movement)?;
        let mut plan = Journal {
            op: Some(Details::movement(action, &self.head, &movement)),
            before,
            after,
            old: self.index,
            new: next,
            from,
            to,
        };
        plan.preflight(repo)?;
        if index::read_for_update(repo)? != plan.old {
            return Err(invalid("index changed; retry"));
        }
        if matches!(movement, Movement::Rewrite(_)) {
            refs.back_up_tip(repo, &self.head)?;
        }
        plan.record(repo)?;
        let verify = matches!(movement, Movement::Switch(_) | Movement::Advance(_, _))
            || matches!(action, "cherry-pick" | "rebase");
        plan.execute(repo, self.lock, verify, || {
            match movement {
                Movement::Stay => (),
                Movement::Switch(other) => refs.switch(other.target())?,
                Movement::Advance(id, _) | Movement::Save(id) | Movement::Rewrite(Some(id)) => {
                    refs.advance(id)?
                }
                Movement::Rewrite(None) => refs.make_unborn()?,
            }
            Ok(())
        })
    }
}

fn registration(
    repo: &Repository,
    mut entry: crate::index::Tracked,
) -> io::Result<crate::index::Tracked> {
    entry.id = repo
        .objects()
        .write_blob(&crate::object::blob::Blob::new(Vec::new()))?;
    entry.intent = true;
    Ok(entry)
}

pub fn move_file(
    repo: &Repository,
    source: &std::path::Path,
    destination: &std::path::Path,
) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    let src = work::relative(repo, source)?;
    let dst = work::relative(repo, destination)?;
    work::validate_target(&dst)?;
    let head = snapshot::from_tip(repo, ws.head.id)?;
    let mut next = ws.index.clone();
    let tracked = next
        .remove(&src)
        .ok_or_else(|| invalid("mv requires a tracked source file"))?;
    if crate::stage::has_picks(&head, &ws.index) {
        return Err(invalid("save or unpick existing picks before moving files"));
    }
    if ws.index.contains_key(&dst) || head.contains_key(&dst) || work::file(repo, &dst)?.is_some() {
        return Err(invalid(
            "destination already exists or is tracked; choose an unused path",
        ));
    }
    let (entry, blob) = work::file(repo, &src)?.ok_or_else(|| invalid("source file is missing"))?;
    repo.objects().write_blob(&blob)?;
    let mut intent = registration(repo, tracked)?;
    intent.mode = entry.mode;
    next.insert(dst.clone(), intent);
    ws.apply(
        next,
        Snapshot::from([(src, entry)]),
        Snapshot::from([(dst, entry)]),
        Movement::Stay,
        "mv",
    )
}

/// Restore exactly one index path. Dirty content needs explicit approval of
/// its current ID and is backed up as a blob for interrupted-operation recovery.
pub fn restore(
    repo: &Repository,
    input: &std::path::Path,
    expected: Option<ObjectId>,
) -> io::Result<()> {
    restore_from(repo, input, expected, None)
}

pub fn restore_from(
    repo: &Repository,
    input: &std::path::Path,
    expected: Option<ObjectId>,
    revision: Option<&str>,
) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    let path = work::relative(repo, input)?;
    let indexed = ws.index.get(&path).copied();
    let target = if let Some(rev) = revision {
        let (id, _) = repo.peeled_revision(rev)?;
        *snapshot::from_commit(repo, id)?
            .get(&path)
            .ok_or_else(|| invalid("file not found in that save"))?
    } else {
        indexed.ok_or_else(|| invalid("restore requires a tracked path or --from <revision>"))?
    };
    if target.intent {
        return Err(invalid(
            "no saved version yet; use 'cogit forget <path>' to stop tracking",
        ));
    }
    let mut from = Snapshot::new();
    match work::file(repo, &path)? {
        Some((actual, blob)) => {
            if indexed.is_none() {
                return Err(invalid(
                    "untracked file in the way; move it aside before restoring",
                ));
            }
            if expected.is_some_and(|id| id != actual.id) {
                return Err(invalid("file changed; review diff and check hash again"));
            }
            if actual == target {
                return Ok(());
            }
            if expected.is_none() && indexed != Some(actual) {
                return Err(invalid(format!("modified file; review diff and back it up, then retry restore with --expect {}",actual.id)));
            }
            repo.objects().write_blob(&blob)?;
            from.insert(path.clone(), actual);
        }
        None if expected.is_some() => return Err(invalid("expected file is now missing")),
        None => (),
    }
    let mut next = ws.index.clone();
    if indexed.is_none() {
        let head = snapshot::from_tip(repo, ws.head.id)?;
        let item = match head.get(&path) {
            Some(entry) => *entry,
            None => registration(repo, target)?,
        };
        next.insert(path.clone(), item);
    }
    ws.apply(
        next,
        from,
        Snapshot::from([(path, target)]),
        Movement::Stay,
        "restore",
    )
}

fn tip(head: &ResolvedRef) -> String {
    format!(
        "{} {}",
        head.target(),
        head.id.map(|id| id.to_string()).unwrap_or_default()
    )
}
fn current(repo: &Repository, path: &[u8]) -> io::Result<Option<Tracked>> {
    work::file(repo, path).map(|value| value.map(|(entry, _)| entry))
}
fn verify_files(repo: &Repository, files: &Snapshot) -> io::Result<()> {
    for (path, file) in files {
        if current(repo, path)? != Some(*file) {
            return Err(invalid("worktree changed during operation"));
        }
    }
    Ok(())
}

struct Journal {
    op: Option<Details>,
    before: String,
    after: String,
    old: Snapshot,
    new: Snapshot,
    from: Snapshot,
    to: Snapshot,
}

impl Journal {
    fn paths(&self) -> BTreeSet<&Vec<u8>> {
        self.from.keys().chain(self.to.keys()).collect()
    }

    fn preflight(&self, repo: &Repository) -> io::Result<()> {
        if let Some(details) = &self.op {
            details.check_format(repo.hash_kind())?;
        }
        self.check_shelf_paths(repo)?;
        if !self.from.is_empty() {
            work::check_names(repo, &self.old)?;
            if self.from.keys().any(|p| !self.old.contains_key(p)) {
                work::check_names(repo, &self.from)?;
            }
        }
        for path in index::skipped(repo)? {
            if self.old.get(&path) != self.new.get(&path)
                || self.from.contains_key(&path)
                || self.to.contains_key(&path)
            {
                return Err(invalid(
                    "operation touches a skipped path; run cogit sparse-checkout disable first",
                ));
            }
        }
        for snapshot in [&self.from, &self.to, &self.new] {
            index::validate_for(repo.hash_kind(), snapshot)?;
            for path in snapshot.keys() {
                work::validate_target(path)?;
            }
        }
        if !self.to.is_empty() {
            spelling::check(repo, &self.new, &self.to)?;
        }
        for file in self.from.values().chain(self.to.values()) {
            repo.objects().read_blob(&file.id)?;
        }
        for path in self.paths() {
            if current(repo, path)?.as_ref() != self.from.get(path) {
                return Err(invalid(format!(
                    "untracked or modified path {:?}; move it aside before retrying",
                    String::from_utf8_lossy(path)
                )));
            }
        }
        Ok(())
    }

    fn write_files(&self, repo: &Repository) -> io::Result<()> {
        for (p, file) in &self.from {
            work::remove(repo, p, *file)?;
        }
        for (p, file) in &self.to {
            work::create(repo, p, *file)?;
        }
        verify_files(repo, &self.to)
    }

    fn encode(&self, hash: HashKind) -> io::Result<Vec<u8>> {
        let mut bytes = format!("COGIT1\n{}\n{}\n", self.before, self.after).into_bytes();
        for entries in [&self.old, &self.new, &self.from, &self.to] {
            let block = index::encode_for(hash, entries)?;
            let n = u32::try_from(block.len()).map_err(|_| invalid("recovery record too large"))?;
            bytes.extend(n.to_be_bytes());
            bytes.extend(block);
        }
        if let Some(op) = &self.op {
            serde_json::to_writer(&mut bytes, op)?;
        }
        bytes.extend(hash.digest(&bytes).as_bytes());
        Ok(bytes)
    }

    fn persist(&self, repo: &Repository) -> io::Result<()> {
        let bytes = self.encode(repo.hash_kind())?;
        let mut temp = tempfile::NamedTempFile::new_in(repo.git_dir())?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(repo.git_dir().join(JOURNAL))
            .map_err(|e| e.error)?;
        Ok(())
    }

    fn load(repo: &Repository) -> io::Result<Self> {
        let path = repo.git_dir().join(JOURNAL);
        if !fs::symlink_metadata(&path)?.is_file() {
            return Err(invalid("unsafe recovery file"));
        }
        Self::decode(&fs::read(path)?, repo.hash_kind())
    }

    fn decode(bytes: &[u8], hash: HashKind) -> io::Result<Self> {
        let bad = || invalid("invalid worktree recovery record; preserve it for manual inspection");
        let (data, sum) = bytes.split_at(bytes.len().saturating_sub(hash.len()));
        if hash.digest(data).as_bytes() != sum {
            return Err(bad());
        }
        let mut lines = data.splitn(4, |&b| b == b'\n');
        if lines.next() != Some(&b"COGIT1"[..]) {
            return Err(bad());
        }
        let mut line =
            || String::from_utf8(lines.next().ok_or_else(bad)?.to_vec()).map_err(|_| bad());
        let before = line()?;
        let after = line()?;
        for tip in [&before, &after] {
            let (name, value) = tip.split_once(' ').ok_or_else(bad)?;
            crate::refs::validate(name)?;
            if !value.is_empty() {
                hash.parse(value)?;
            }
        }
        let mut rest = lines.next().ok_or_else(bad)?;
        let mut block = || {
            let (len, tail) = rest.split_first_chunk::<4>().ok_or_else(bad)?;
            let (raw, remaining) = tail
                .split_at_checked(u32::from_be_bytes(*len) as usize)
                .ok_or_else(bad)?;
            rest = remaining;
            index::decode_for(hash, raw)
        };
        let plan = Self {
            before,
            after,
            old: block()?,
            new: block()?,
            from: block()?,
            to: block()?,
            op: if rest.is_empty() {
                None
            } else {
                Some(serde_json::from_slice(rest).map_err(|_| bad())?)
            },
        };
        if let Some(details) = &plan.op {
            details.check_format(hash)?;
        }
        Ok(plan)
    }
}

/// Roll back interrupted file/index publication, or finalize if HEAD is already
/// committed. Never overwrite edits made after the interruption.
pub fn recover(repo: &Repository) -> io::Result<&'static str> {
    let _guard = guard(repo, true)?;
    if let Some(result) = index::sparse::recover(repo)? {
        return Ok(result);
    }
    let plan = Journal::load(repo)?;
    let lock = IndexLock::acquire(repo)?;
    let head = repo.resolve_ref("HEAD")?;
    let _refs = LockedHead::acquire_recovery(repo, &head, None)?;
    let actual = index::read(repo)?;
    let done = if let Some(op) = &plan.op {
        op.published(repo)?
    } else {
        tip(&head) == plan.after && plan.before != plan.after
    };
    if done {
        if actual != plan.new {
            return Err(invalid("published HEAD but index has changed"));
        }
        // Keep the checkout verification even if only the cursor remains to
        // publish. A save or branch rename must not require a clean worktree.
        if let Some(op) = &plan.op {
            op.verify_published(repo, &plan)?;
            op.finish(repo)?;
        } else if !plan.from.is_empty() || !plan.to.is_empty() {
            verify_files(repo, &plan.new)?;
        }
    } else {
        // New records compare the full ref set in published(), including
        // both sides of a branch rename. Only old journals rely on tip text.
        if (plan.op.is_none() && tip(&head) != plan.before)
            || (actual != plan.old && actual != plan.new)
        {
            return Err(invalid("HEAD or index changed; refusing recovery"));
        }
        let mut undo = Vec::new();
        let mut ambiguous = Vec::new();
        for path in plan.paths() {
            let was = plan.from.get(path).copied();
            let now = match current(repo, path) {
                // Older journals could contain an unrepresentable destination
                // below a missing parent. With no preimage there is nothing to
                // restore there. Leave that path entirely untouched.
                Err(e)
                    if was.is_none()
                        && e.raw_os_error()
                            == Some(rustix::io::Errno::NAMETOOLONG.raw_os_error()) =>
                {
                    continue
                }
                other => other?,
            };
            if now == was {
                continue;
            }
            // The journal records intent, not ownership. Even an exact match
            // for `to` may have arrived after a crash before the first write.
            if now.is_some() {
                ambiguous.push(format!("{:?}", std::ffi::OsStr::from_bytes(path)));
            } else if let Some(entry) = was {
                repo.objects().read_blob(&entry.id)?;
                undo.push((path, entry));
            }
        }
        if !ambiguous.is_empty() {
            return Err(invalid(format!(
                "cannot identify who wrote these files; move them aside and retry cogit recover: {}",
                ambiguous.join(", ")
            )));
        }
        // Restore only missing files, with no-replace publication. Never unlink
        // a worktree path during recovery, even if it appeared after the scan.
        for (path, entry) in undo {
            work::create(repo, path, entry)?;
        }
        if actual != plan.old {
            lock.publish(&actual, &plan.old)?;
        }
    }
    fs::remove_file(repo.git_dir().join(JOURNAL))?;
    Ok(if done {
        "Finished published update"
    } else {
        "Restored previous files and index"
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::{blob::Blob, tree::Mode};

    #[test]
    fn inherited_descriptor_must_not_extend_the_workspace_lock() {
        let root = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(root.path()).unwrap();
        let held = guard(&repo, false).unwrap();
        // dup and fork share the same open file description. Keep a duplicate
        // alive to model a sibling test's child between fork and exec.
        let inherited = held.try_clone().unwrap();
        assert!(guard(&repo, false).is_err());
        drop(held);
        let next = guard(&repo, false).unwrap();
        drop(inherited);
        assert!(guard(&repo, false).is_err());
        drop(next);
        Workspace::begin(&repo).unwrap();
    }

    fn plan(repo: &Repository) -> Journal {
        let entry = |text: &[u8]| Tracked {
            mode: Mode::File,
            intent: false,
            id: repo
                .objects()
                .write_blob(&Blob::new(text.to_vec()))
                .unwrap(),
        };
        let old = Snapshot::from([(b"old".to_vec(), entry(b"contents"))]);
        let new = Snapshot::from([
            (b"a".to_vec(), entry(b"first")),
            (b"z".to_vec(), entry(b"last")),
        ]);
        work::create(repo, b"old", old[b"old".as_slice()]).unwrap();
        IndexLock::acquire(repo)
            .unwrap()
            .publish(&Snapshot::new(), &old)
            .unwrap();
        Journal {
            op: None,
            before: tip(&repo.resolve_ref("HEAD").unwrap()),
            after: "refs/heads/elsewhere ".into(),
            from: old.clone(),
            to: new.clone(),
            old,
            new,
        }
    }

    #[test]
    fn recovery_handles_legacy_overlong_destinations_without_discarding_preimages() {
        for path in [
            format!("fresh/{}", "x".repeat(256)),
            format!("fresh/{}/leaf", "y".repeat(256)),
        ] {
            let root = tempfile::tempdir().unwrap();
            let (repo, _) = Repository::init(root.path()).unwrap();
            let mut p = plan(&repo);
            let entry = p.new[b"a".as_slice()];
            p.new = Snapshot::from([(path.into_bytes(), entry)]);
            p.to = p.new.clone();
            assert!(p.preflight(&repo).is_err());
            assert!(!root.path().join("fresh").exists());
            // Simulate the old version stopping after unlink and mkdir.
            p.persist(&repo).unwrap();
            fs::remove_file(root.path().join("old")).unwrap();
            fs::create_dir(root.path().join("fresh")).unwrap();
            let user = root.path().join("fresh/notes");
            fs::write(&user, b"keep").unwrap();
            recover(&repo).unwrap();
            verify_files(&repo, &p.old).unwrap();
            assert_eq!(index::read(&repo).unwrap(), p.old);
            assert_eq!(tip(&repo.resolve_ref("HEAD").unwrap()), p.before);
            assert_eq!(fs::read(user).unwrap(), b"keep");
            assert!(!repo.git_dir().join(JOURNAL).exists());
            Workspace::begin(&repo).unwrap();
        }
    }

    #[test]
    fn recovery_preserves_identical_untracked_file_created_before_first_write() {
        use std::os::unix::fs::MetadataExt;
        let root = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(root.path()).unwrap();
        let p = plan(&repo);
        p.preflight(&repo).unwrap();
        p.persist(&repo).unwrap(); // interrupted before write_files
        let journal = repo.git_dir().join(JOURNAL);
        let record = fs::read(&journal).unwrap();
        let index = fs::read(repo.git_dir().join("index")).unwrap();
        let user = root.path().join("a");
        fs::write(&user, b"first").unwrap();
        let ino = fs::metadata(&user).unwrap().ino();
        assert_eq!(
            current(&repo, b"a").unwrap(),
            p.to.get(b"a".as_slice()).copied()
        );
        let result = recover(&repo);
        assert!(user.exists(), "recovery deleted a user's identical file");
        assert_eq!(fs::metadata(&user).unwrap().ino(), ino);
        assert_eq!(fs::read(&user).unwrap(), b"first");
        assert!(result.unwrap_err().to_string().contains("\"a\""));
        assert_eq!(fs::read(&journal).unwrap(), record);
        assert_eq!(fs::read(repo.git_dir().join("index")).unwrap(), index);
        assert_eq!(tip(&repo.resolve_ref("HEAD").unwrap()), p.before);
        verify_files(&repo, &p.old).unwrap();
        let saved = root.path().join("saved");
        fs::rename(user, &saved).unwrap();
        recover(&repo).unwrap();
        assert_eq!(fs::read(saved).unwrap(), b"first");
        assert!(!journal.exists());
    }

    #[test]
    fn late_collision_keeps_user_bytes_and_recovery_restores_partial_checkout() {
        let root = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(root.path()).unwrap();
        let p = plan(&repo);
        let lock = guard(&repo, false).unwrap();
        assert!(guard(&repo, false).is_err());
        p.preflight(&repo).unwrap();
        p.persist(&repo).unwrap();
        fs::write(root.path().join("z"), b"late arrival").unwrap();
        assert!(p.write_files(&repo).is_err());
        drop(lock);
        assert_eq!(fs::read(root.path().join("a")).unwrap(), b"first");
        assert!(!root.path().join("old").exists());
        assert!(guard(&repo, false).is_err());
        let message = recover(&repo).unwrap_err().to_string();
        assert!(message.contains("\"a\"") && message.contains("\"z\""));
        assert!(!root.path().join("old").exists());
        assert_eq!(fs::read(root.path().join("z")).unwrap(), b"late arrival");
        fs::rename(root.path().join("a"), root.path().join("saved-a")).unwrap();
        fs::rename(root.path().join("z"), root.path().join("saved")).unwrap();
        recover(&repo).unwrap();
        assert_eq!(fs::read(root.path().join("old")).unwrap(), b"contents");
        assert!(!root.path().join("a").exists());
        assert_eq!(index::read(&repo).unwrap(), p.old);
        assert_eq!(tip(&repo.resolve_ref("HEAD").unwrap()), p.before);
        assert!(!repo.git_dir().join(JOURNAL).exists());
    }

    #[test]
    fn interrupted_save_recovers_the_index_without_touching_later_edits() {
        for published in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let (repo, _) = Repository::init(root.path()).unwrap();
            let mut p = plan(&repo);
            p.from.clear();
            p.to.clear();
            p.persist(&repo).unwrap();
            IndexLock::acquire(&repo)
                .unwrap()
                .publish(&p.old, &p.new)
                .unwrap();
            if published {
                fs::write(repo.git_dir().join("HEAD"), "ref: refs/heads/elsewhere\n").unwrap();
            }
            fs::write(root.path().join("a"), b"not part of the save").unwrap();
            recover(&repo).unwrap();
            assert_eq!(
                index::read(&repo).unwrap(),
                if published { p.new } else { p.old }
            );
            assert_eq!(
                fs::read(root.path().join("a")).unwrap(),
                b"not part of the save"
            );
            assert!(!repo.git_dir().join(JOURNAL).exists());
        }
    }

    #[test]
    fn recovering_unsave_of_first_commit_distinguishes_an_unborn_tip() {
        use crate::object::{
            commit::{Commit, Signature},
            Object,
        };
        for published in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let (repo, _) = Repository::init(root.path()).unwrap();
            let mut p = plan(&repo);
            let author = Signature::new("Demo", "demo@example.com", "1 +0000").unwrap();
            let tree = snapshot::write_tree(&repo, &p.old).unwrap();
            let commit =
                Commit::new(tree, vec![], author.clone(), author, b"root\n".to_vec()).unwrap();
            let old = repo.objects().write(&Object::Commit(commit)).unwrap();
            p.after = tip(&repo.resolve_ref("HEAD").unwrap());
            repo.update_ref("HEAD", old, None).unwrap();
            let head = repo.resolve_ref("HEAD").unwrap();
            p.before = tip(&head);
            p.from.clear();
            p.to.clear();
            p.new = p.old.clone();
            let intent = p.new.get_mut(b"old".as_slice()).unwrap();
            intent.id = repo.objects().write_blob(&Blob::new(Vec::new())).unwrap();
            intent.intent = true;
            {
                let mut refs = LockedHead::acquire(&repo, &head, None).unwrap();
                refs.back_up_tip(&repo, &head).unwrap();
                p.persist(&repo).unwrap();
                IndexLock::acquire(&repo)
                    .unwrap()
                    .publish(&p.old, &p.new)
                    .unwrap();
                if published {
                    refs.make_unborn().unwrap();
                }
            }
            fs::write(root.path().join("old"), b"latest").unwrap();
            recover(&repo).unwrap();
            assert_eq!(
                index::read(&repo).unwrap(),
                if published { p.new } else { p.old }
            );
            assert_eq!(
                repo.resolve_ref("HEAD").unwrap().id,
                (!published).then_some(old)
            );
            assert_eq!(
                repo.resolve_ref(&format!("refs/cogit/backup/{old}"))
                    .unwrap()
                    .id,
                Some(old)
            );
            assert_eq!(fs::read(root.path().join("old")).unwrap(), b"latest");
        }
    }

    #[test]
    fn recovery_distinguishes_before_and_after_head_publication() {
        for published in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let (repo, _) = Repository::init(root.path()).unwrap();
            let p = plan(&repo);
            p.persist(&repo).unwrap();
            p.write_files(&repo).unwrap();
            IndexLock::acquire(&repo)
                .unwrap()
                .publish(&p.old, &p.new)
                .unwrap();
            if published {
                fs::write(repo.git_dir().join("HEAD"), "ref: refs/heads/elsewhere\n").unwrap();
            } else {
                assert!(recover(&repo).is_err());
                assert_eq!(index::read(&repo).unwrap(), p.new);
                verify_files(&repo, &p.new).unwrap();
                for name in ["a", "z"] {
                    fs::rename(
                        root.path().join(name),
                        root.path().join(format!("saved-{name}")),
                    )
                    .unwrap();
                }
            }
            recover(&repo).unwrap();
            let expected = if published { p.new } else { p.old };
            assert_eq!(index::read(&repo).unwrap(), expected);
            verify_files(&repo, &expected).unwrap();
        }
    }

    #[test]
    fn recheck_before_removal_rejects_changed_preimage() {
        let root = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(root.path()).unwrap();
        let p = plan(&repo);
        p.preflight(&repo).unwrap();
        fs::write(root.path().join("old"), b"edited").unwrap();
        assert!(p.write_files(&repo).is_err());
        assert_eq!(fs::read(root.path().join("old")).unwrap(), b"edited");
    }
}
