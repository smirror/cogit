//! Immutable local operations reuse the recovery plan's four Git indexes.
//! A small cursor file is published last. A journal includes both cursors so
//! recovery can distinguish a committed index-only operation from a partial one.
use super::*;
use crate::refs::{loose_value, Transaction, Values};
use serde::{Deserialize, Serialize};

pub(crate) mod convert;
#[path = "gc_roots.rs"]
mod gc_roots;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Cursor {
    undo: Vec<String>,
    redo: Vec<String>,
    shelf: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Details {
    action: String,
    before: Values,
    after: Values,
    transition: Option<(Cursor, Cursor)>,
    // Only unshelve consumes a shelf; undo must restore its original ID.
    consumes: Option<String>,
    // A reversed or repeated checkout verifies only paths it writes. Old
    // journals default to the stricter original-checkout rule.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    replaying: bool,
}

fn read(repo: &Repository, name: &str) -> io::Result<Vec<u8>> {
    let path = repo.git_dir().join(name);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(invalid("unsafe local operation file"));
    }
    fs::read(path)
}

fn write(repo: &Repository, name: &str, data: &[u8], replace: bool) -> io::Result<()> {
    let path = repo.git_dir().join(name);
    let mut temp = tempfile::NamedTempFile::new_in(repo.git_dir())?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    }
    .map_err(|e| e.error)?;
    Ok(())
}

impl Cursor {
    fn check_format(&self, hash: HashKind) -> io::Result<()> {
        for id in self.undo.iter().chain(&self.redo).chain(&self.shelf) {
            hash.parse(id)?;
        }
        Ok(())
    }

    fn load(repo: &Repository) -> io::Result<Self> {
        let bytes = match read(repo, "operations") {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            other => other?,
        };
        let (raw, sum) = bytes.split_at(bytes.len().saturating_sub(repo.hash_kind().len()));
        if repo.hash_kind().digest(raw).as_bytes() != sum {
            return Err(invalid(
                "invalid operation history checksum; preserve .cogit/operations",
            ));
        }
        let cursor: Self = serde_json::from_slice(raw)?;
        cursor.check_format(repo.hash_kind())?;
        Ok(cursor)
    }

    fn publish(&self, repo: &Repository) -> io::Result<()> {
        let mut data = serde_json::to_vec(self)?;
        data.extend(repo.hash_kind().digest(&data).as_bytes());
        write(repo, "operations", &data, true)
    }
}

impl Details {
    pub(super) fn check_format(&self, hash: HashKind) -> io::Result<()> {
        for value in self.before.values().chain(self.after.values()).flatten() {
            if let Some(name) = value.strip_prefix("ref: ") {
                crate::refs::validate(name)?;
            } else {
                hash.parse(value)?;
            }
        }
        if let Some((before, after)) = &self.transition {
            before.check_format(hash)?;
            after.check_format(hash)?;
        }
        if let Some(id) = &self.consumes {
            hash.parse(id)?;
        }
        Ok(())
    }

    pub(super) fn movement(action: &str, head: &ResolvedRef, movement: &Movement<'_>) -> Self {
        let mut before = head.values();
        if let Movement::Switch(other) | Movement::Advance(_, other) = movement {
            before.extend(other.values());
        }
        let mut after = before.clone();
        match movement {
            Movement::Stay => (),
            Movement::Switch(other) => {
                after.insert("HEAD".into(), Some(format!("ref: {}", other.target())));
            }
            Movement::Save(id) | Movement::Advance(id, _) | Movement::Rewrite(Some(id)) => {
                after.insert(head.target().into(), Some(id.to_string()));
            }
            Movement::Rewrite(None) => {
                after.insert(head.target().into(), None);
            }
        }
        Self {
            action: action.into(),
            before,
            after,
            transition: None,
            consumes: None,
            replaying: false,
        }
    }

    fn update_shelf(&self, cursor: &mut Cursor, id: &str, forward: bool) -> io::Result<()> {
        let (shelf, create) = match self.action.as_str() {
            "shelve" => (id, forward),
            "unshelve" => (
                self.consumes
                    .as_deref()
                    .ok_or_else(|| invalid("missing shelf ID"))?,
                !forward,
            ),
            _ => return Ok(()),
        };
        match (create, cursor.shelf.as_deref()) {
            (true, None) => cursor.shelf = Some(shelf.to_owned()),
            (false, Some(actual)) if actual == shelf => cursor.shelf = None,
            _ => {
                return Err(invalid(
                    "shelf changed; inspect your working files before retrying",
                ))
            }
        }
        Ok(())
    }

    fn matches(&self, repo: &Repository, values: &Values) -> io::Result<bool> {
        for (name, expected) in values {
            if loose_value(repo, name)? != *expected {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn published(&self, repo: &Repository) -> io::Result<bool> {
        let (before, after) = self
            .transition
            .as_ref()
            .ok_or_else(|| invalid("missing operation cursors"))?;
        let current = Cursor::load(repo)?;
        if self.matches(repo, &self.after)? && (self.before != self.after || current == *after) {
            return Ok(true);
        }
        if current == *before && self.matches(repo, &self.before)? {
            return Ok(false);
        }
        Err(invalid(
            "partial or unexpected ref update; preserve both names and inspect the recovery record",
        ))
    }

    pub(super) fn verify_published(&self, repo: &Repository, plan: &Journal) -> io::Result<()> {
        if !self.replaying
            && matches!(
                self.action.as_str(),
                "switch" | "merge" | "cherry-pick" | "rebase"
            )
            && (!plan.from.is_empty() || !plan.to.is_empty())
        {
            verify_files(repo, &plan.new)
        } else {
            verify_files(repo, &plan.to)
        }
    }

    pub(super) fn finish(&self, repo: &Repository) -> io::Result<()> {
        let (before, after) = self
            .transition
            .as_ref()
            .ok_or_else(|| invalid("missing operation cursors"))?;
        let current = Cursor::load(repo)?;
        if current == *after {
            return Ok(());
        }
        if current != *before {
            return Err(invalid(
                "operation history changed; refusing to overwrite it",
            ));
        }
        after.publish(repo)
    }
}

impl Journal {
    fn operation(&self) -> io::Result<&Details> {
        self.op
            .as_ref()
            .ok_or_else(|| invalid("missing operation metadata"))
    }

    pub(super) fn record(&mut self, repo: &Repository) -> io::Result<()> {
        let before = Cursor::load(repo)?;
        let mut after = before.clone();
        let bytes = self.encode(repo.hash_kind())?;
        let id = repo.hash_kind().digest(&bytes).to_string();
        let name = format!("operation-{id}");
        match write(repo, &name, &bytes, false) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists && read(repo, &name)? == bytes => (),
            result => result?,
        }
        self.operation()?.update_shelf(&mut after, &id, true)?;
        after.undo.push(id);
        after.redo.clear();
        self.op.as_mut().unwrap().transition = Some((before, after));
        Ok(())
    }

    fn entry(repo: &Repository, id: &str) -> io::Result<Self> {
        let id = repo
            .hash_kind()
            .parse(id)
            .map_err(|_| invalid("invalid operation ID"))?;
        let bytes = read(repo, &format!("operation-{id}"))
            .map_err(|e| invalid(format!("cannot read local operation {id}: {e}")))?;
        if repo.hash_kind().digest(&bytes) != id {
            return Err(invalid("corrupt local operation"));
        }
        let plan = Self::decode(&bytes, repo.hash_kind())?;
        if plan.operation()?.transition.is_some() {
            return Err(invalid("unexpected operation cursor"));
        }
        Ok(plan)
    }

    fn reverse(&mut self) {
        use std::mem::swap;
        swap(&mut self.old, &mut self.new);
        swap(&mut self.from, &mut self.to);
        swap(&mut self.before, &mut self.after);
        let op = self.op.as_mut().unwrap();
        swap(&mut op.before, &mut op.after);
    }

    pub(super) fn execute(
        &self,
        repo: &Repository,
        lock: IndexLock<'_>,
        verify: bool,
        publish: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        self.persist(repo)?;
        let result = (|| -> io::Result<()> {
            self.write_files(repo)?;
            self.check_shelf_paths(repo)?;
            if verify {
                verify_files(repo, &self.new)?;
            }
            if self.old != self.new {
                lock.publish(&self.old, &self.new)?;
            }
            publish()?;
            self.operation()?.finish(repo)?;
            fs::remove_file(repo.git_dir().join(JOURNAL))
        })();
        result.map_err(|e| io::Error::other(format!("{e}; {RECOVER}")))
    }

    /// Shelf paths with only an index change have no file preimage in the
    /// journal. In either direction their expected worktree state is HEAD:
    /// e.g. a missing new registration must still be absent on unshelve.
    pub(super) fn check_shelf_paths(&self, repo: &Repository) -> io::Result<()> {
        if !matches!(
            self.op.as_ref().map(|op| op.action.as_str()),
            Some("shelve" | "unshelve")
        ) {
            return Ok(());
        }
        let paths = self
            .old
            .keys()
            .chain(self.new.keys())
            .filter(|p| {
                self.old.get(*p) != self.new.get(*p)
                    && !self.from.contains_key(*p)
                    && !self.to.contains_key(*p)
            })
            .collect::<BTreeSet<_>>();
        if paths.is_empty() {
            return Ok(());
        }
        let head = snapshot::from_tip(repo, repo.resolve_ref("HEAD")?.id)?;
        for path in paths {
            if current(repo, path)?.as_ref() != head.get(path) {
                return Err(invalid(format!(
                    "shelf path {:?} changed; move it aside or restore its expected state before retrying",
                    std::ffi::OsStr::from_bytes(path)
                )));
            }
        }
        Ok(())
    }

    fn apply_refs(&self, repo: &Repository, lock: IndexLock<'_>) -> io::Result<()> {
        let op = self.operation()?;
        let mut refs = Transaction::lock(repo, &op.before, &op.after)?;
        if index::read_for_update(repo)? != self.old {
            return Err(invalid(
                "index changed; review cogit status before retrying",
            ));
        }
        self.preflight(repo)?;
        self.execute(repo, lock, false, || refs.publish(&op.before, &op.after))
    }

    fn preview(&self, repo: &Repository) -> io::Result<()> {
        match fs::symlink_metadata(repo.git_dir().join("index.lock")) {
            Ok(_) => {
                return Err(invalid(
                    "index locked; retry after the other writer finishes",
                ))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let op = self.operation()?;
        Transaction::preview(repo, &op.before, &op.after)?;
        if index::read_for_update(repo)? != self.old {
            return Err(invalid(
                "index changed; review cogit status before retrying",
            ));
        }
        self.preflight(repo)
    }

    fn summary(&self, verb: &str) -> io::Result<Vec<u8>> {
        let op = self.operation()?;
        let mut out = Vec::new();
        writeln!(out, "{verb} {}", op.action)?;
        for (name, value) in &op.after {
            if op.before.get(name) != Some(value) {
                writeln!(
                    out,
                    "  {name} -> {}",
                    value.as_deref().unwrap_or("(absent)")
                )?;
            }
        }
        for path in self
            .old
            .keys()
            .chain(self.new.keys())
            .collect::<BTreeSet<_>>()
        {
            if self.old.get(path) != self.new.get(path) {
                writeln!(out, "  index {:?}", std::ffi::OsStr::from_bytes(path))?;
            }
        }
        for path in self.paths() {
            let action = if !self.to.contains_key(path) {
                "remove"
            } else if self.from.contains_key(path) {
                "replace"
            } else {
                "create"
            };
            writeln!(out, "  {action} {:?}", std::ffi::OsStr::from_bytes(path))?;
        }
        Ok(out)
    }
}

impl Workspace<'_> {
    pub(crate) fn change_refs(self, action: &str, before: Values, after: Values) -> io::Result<()> {
        let mut plan = Journal {
            before: tip(&self.head),
            after: tip(&self.head),
            old: self.index.clone(),
            new: self.index,
            from: Snapshot::new(),
            to: Snapshot::new(),
            op: Some(Details {
                action: action.into(),
                before,
                after,
                transition: None,
                consumes: None,
                replaying: false,
            }),
        };
        plan.record(self.repo)?;
        plan.apply_refs(self.repo, self.lock)
    }
}

#[test]
fn interrupted_switch_checks_files_before_finishing_the_cursor() {
    use crate::object::{
        blob::Blob,
        commit::{Commit, Signature},
        tree::Mode,
        Object,
    };
    let dir = tempfile::tempdir().unwrap();
    let (repo, _) = Repository::init(dir.path()).unwrap();
    let data = Blob::new(b"original".to_vec());
    let entry = Tracked {
        mode: Mode::File,
        intent: false,
        id: repo.objects().write_blob(&data).unwrap(),
    };
    let new = Snapshot::from([(b"a".to_vec(), entry)]);
    let sig = Signature::new("Demo", "demo@example.com", "1 +0000").unwrap();
    let tree = snapshot::write_tree(&repo, &new).unwrap();
    let commit = Commit::new(tree, vec![], sig.clone(), sig, b"root\n".to_vec()).unwrap();
    let id = repo.objects().write(&Object::Commit(commit)).unwrap();
    repo.update_ref("refs/heads/topic", id, None).unwrap();
    let head = repo.resolve_ref("HEAD").unwrap();
    let topic = repo.resolve_ref("refs/heads/topic").unwrap();
    let mut plan = Journal {
        before: tip(&head),
        after: tip(&topic),
        old: Snapshot::new(),
        new: new.clone(),
        from: Snapshot::new(),
        to: new,
        op: Some(Details::movement(
            "switch",
            &head,
            &Movement::Switch(&topic),
        )),
    };
    plan.record(&repo).unwrap();
    plan.persist(&repo).unwrap();
    plan.write_files(&repo).unwrap();
    IndexLock::acquire(&repo)
        .unwrap()
        .publish(&plan.old, &plan.new)
        .unwrap();
    LockedHead::acquire(&repo, &head, Some(&topic))
        .unwrap()
        .switch(topic.target())
        .unwrap();
    let a = dir.path().join("a");
    fs::write(&a, b"post-crash edits").unwrap();
    assert!(recover(&repo).is_err());
    assert_eq!(fs::read(&a).unwrap(), b"post-crash edits");
    assert!(Cursor::load(&repo).unwrap().undo.is_empty());
    fs::rename(&a, dir.path().join("aside")).unwrap();
    work::create(&repo, b"a", entry).unwrap();
    // A replay writes only its recorded patch. Recovery must not turn
    // unrelated worktree bytes into an additional cleanliness requirement.
    let mut replayed = Journal::load(&repo).unwrap();
    replayed.new.insert(b"other".to_vec(), entry);
    fs::write(dir.path().join("other"), b"unrelated edit").unwrap();
    assert!(replayed
        .operation()
        .unwrap()
        .verify_published(&repo, &replayed)
        .is_err());
    replayed.op.as_mut().unwrap().replaying = true;
    let decoded = Journal::decode(
        &replayed.encode(repo.hash_kind()).unwrap(),
        repo.hash_kind(),
    )
    .unwrap();
    decoded
        .operation()
        .unwrap()
        .verify_published(&repo, &decoded)
        .unwrap();
    recover(&repo).unwrap();
    replay(&repo, false, false).unwrap();
    assert_eq!(repo.resolve_ref("HEAD").unwrap(), head);
    assert_eq!(
        fs::read(dir.path().join("aside")).unwrap(),
        b"post-crash edits"
    );
}

#[test]
fn recovery_observes_cursor_publication_for_index_only_undo() {
    for published in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (repo, _) = Repository::init(dir.path()).unwrap();
        let path = repo.work_tree().join("later");
        fs::write(&path, "private").unwrap();
        let entry = work::file(&repo, b"later").unwrap().unwrap();
        repo.objects().write_blob(&entry.1).unwrap();
        Workspace::begin(&repo)
            .unwrap()
            .stage(Snapshot::from([(b"later".to_vec(), entry.0)]), "pick")
            .unwrap();
        let before = Cursor::load(&repo).unwrap();
        let mut after = before.clone();
        let id = after.undo.pop().unwrap();
        let mut plan = Journal::entry(&repo, &id).unwrap();
        plan.reverse();
        after.redo.push(id);
        plan.op.as_mut().unwrap().transition = Some((before, after));
        plan.persist(&repo).unwrap();
        IndexLock::acquire(&repo)
            .unwrap()
            .publish(&plan.old, &plan.new)
            .unwrap();
        if published {
            plan.operation().unwrap().finish(&repo).unwrap();
        }
        recover(&repo).unwrap();
        assert_eq!(index::read(&repo).unwrap().is_empty(), published);
        replay(&repo, published, false).unwrap();
        assert_ne!(index::read(&repo).unwrap().is_empty(), published);
        assert_eq!(fs::read(path).unwrap(), b"private");
    }
}

/// One repository-local shelf. Only tracked paths are candidates for removal;
/// a forgotten path that still exists must not be read into the shelf.
pub fn shelve(repo: &Repository) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    if Cursor::load(repo)?.shelf.is_some() {
        return Err(invalid("shelf occupied; run cogit unshelve first"));
    }
    let head = snapshot::from_tip(repo, ws.head.id)?;
    let mut from = Snapshot::new();
    let mut to = Snapshot::new();
    let skipped = index::skipped(repo)?;
    for path in ws.index.keys().chain(head.keys()).collect::<BTreeSet<_>>() {
        if skipped.contains(path) {
            continue;
        }
        let original = head.get(path).copied();
        let current = if ws.index.contains_key(path) {
            work::file(repo, path)?
        } else {
            None
        };
        if current.as_ref().map(|p| p.0) == original {
            continue;
        }
        if let Some((entry, blob)) = current {
            repo.objects().write_blob(&blob)?;
            from.insert(path.clone(), entry);
        }
        if let Some(saved) = original {
            to.insert(path.clone(), saved);
        }
    }
    if from.is_empty() && to.is_empty() && ws.index == head {
        return Err(invalid(
            "no tracked changes to shelve; use cogit track for new files",
        ));
    }
    for entry in ws.index.values() {
        repo.objects().read_blob(&entry.id)?;
    }
    ws.apply(head, from, to, Movement::Stay, "shelve")
}

pub fn unshelve(repo: &Repository) -> io::Result<()> {
    let ws = Workspace::begin(repo)?;
    let id = Cursor::load(repo)?
        .shelf
        .ok_or_else(|| invalid("no shelf; run cogit shelve first"))?;
    let mut plan = Journal::entry(repo, &id)?;
    if plan.operation()?.action != "shelve"
        || plan.operation()?.after != ws.head.values()
        || plan.new != ws.index
    {
        return Err(invalid(
            "shelf needs the original branch, save and index; return to that state before retrying",
        ));
    }
    plan.reverse();
    let op = plan.op.as_mut().unwrap();
    op.action = "unshelve".into();
    op.consumes = Some(id);
    plan.preflight(repo)?;
    for entry in plan.new.values() {
        repo.objects().read_blob(&entry.id)?;
    }
    plan.record(repo)?;
    plan.apply_refs(repo, ws.lock)
}

/// A compact view of the current commit and the applied side of the local
/// operation cursor. No snapshots, object writes or index/ref reservations.
pub fn context(
    repo: &Repository,
    changes: impl FnOnce(&Repository) -> io::Result<Vec<u8>>,
) -> io::Result<Vec<u8>> {
    // Keep the same guard across history, preview and working changes. A
    // cooperating writer must not move the cursor between sections.
    let _guard = guard(repo, false)?;
    let head = repo.resolve_ref("HEAD")?;
    let entries = index::read(repo)?;
    let mut out = Vec::new();
    write!(out, "@ {} ", head.target())?;
    if let Some(id) = head.id {
        let crate::object::Object::Commit(commit) = repo.objects().read(&id)? else {
            return Err(invalid("expected HEAD commit"));
        };
        let title = commit
            .message()
            .split(|b| *b == b'\n')
            .next()
            .unwrap_or_default();
        writeln!(out, "{id} {:?}", String::from_utf8_lossy(title))?;
        for parent in commit.parents() {
            writeln!(out, "  parent {parent}")?;
        }
    } else {
        writeln!(out, "(no saves yet)")?;
    }
    let cursor = Cursor::load(repo)?;
    writeln!(out, "Recent applied operations (newest first):")?;
    for id in cursor.undo.iter().rev().take(3) {
        let entry = Journal::entry(repo, id)?;
        writeln!(out, "  {} {}", &id[..12], entry.operation()?.action)?;
    }
    match replay_locked(repo, cursor, false, true) {
        Ok(summary) => out.extend(summary),
        Err(e) => writeln!(out, "Cannot undo: {e}")?,
    }
    let status = changes(repo)?;
    // Native Git does not participate in our flock.
    if head != repo.resolve_ref("HEAD")? || entries != index::read(repo)? {
        return Err(invalid(
            "HEAD or index changed while reading context; retry",
        ));
    }
    out.extend_from_slice(b"Working changes:\n");
    if status.is_empty() {
        out.extend_from_slice(b"  (none)\n");
    } else {
        out.extend(status);
    }
    Ok(out)
}

pub fn replay(repo: &Repository, redo: bool, preview: bool) -> io::Result<Vec<u8>> {
    let _guard = guard(repo, false)?;
    replay_locked(repo, Cursor::load(repo)?, redo, preview)
}

fn replay_locked(
    repo: &Repository,
    before: Cursor,
    redo: bool,
    preview: bool,
) -> io::Result<Vec<u8>> {
    let mut after = before.clone();
    let verb = if redo { "redo" } else { "undo" };
    let (src, dst) = if redo {
        (&mut after.redo, &mut after.undo)
    } else {
        (&mut after.undo, &mut after.redo)
    };
    let id = src.pop().ok_or_else(|| {
        invalid(format!(
            "nothing to {verb}; use cogit status to inspect your work"
        ))
    })?;
    let mut plan = Journal::entry(repo, &id)?;
    dst.push(id.clone());
    plan.operation()?.update_shelf(&mut after, &id, redo)?;
    if !redo {
        plan.reverse();
    }
    let summary = plan.summary(verb)?;
    if preview {
        plan.preview(repo).map_err(|e| {
            invalid(format!(
                "{}: {e}",
                String::from_utf8_lossy(&summary).trim_end()
            ))
        })?;
    }
    // A deletion may have an empty pre-save index but the old tip still
    // needs its original tree. Check these separately, even in previews.
    let mut tips = std::collections::HashSet::new();
    for value in plan.operation()?.after.values().flatten() {
        if !value.starts_with("ref: ") {
            let id: ObjectId = value
                .parse()
                .map_err(|_| invalid("invalid replay target"))?;
            if tips.insert(id) {
                let (tip, _) = repo.peel(id, repo.objects().read(&id)?)?;
                snapshot::from_commit(repo, tip)?;
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    for entry in plan.new.values() {
        if seen.insert(entry.id) {
            repo.objects().read_blob(&entry.id)?;
        }
    }
    if preview {
        return Ok(summary);
    }
    let op = plan.op.as_mut().unwrap();
    op.transition = Some((before, after));
    op.replaying = true;
    plan.apply_refs(repo, IndexLock::acquire(repo)?)?;
    Ok(summary)
}
