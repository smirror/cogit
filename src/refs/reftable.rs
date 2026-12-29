//! One logical snapshot for a symbolic chain; one immutable table for all
//! changed refs and their reflogs. Full compaction alone may drop tombstones.
mod codec;
pub(crate) mod convert;
mod stack;

use super::*;
use stack::Stack;
pub(super) use stack::Writer;
pub(crate) use stack::{init, manifest};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Clone)]
enum Value {
    Direct(ObjectId, Option<ObjectId>),
    Symbolic(String),
}

#[derive(Clone)]
struct Log {
    old: ObjectId,
    new: ObjectId,
    name: String,
    email: String,
    seconds: usize,
    zone: i16,
    message: String,
}

impl Log {
    fn new(old: ObjectId, new: ObjectId, message: &str) -> io::Result<Self> {
        let who = reflog::identity()?;
        let (name, rest) = who.as_str().split_once(" <").ok_or_else(changed)?;
        let (email, date) = rest.split_once("> ").ok_or_else(changed)?;
        let (seconds, zone) = date.split_once(' ').ok_or_else(changed)?;
        let hhmm: i16 = zone.parse().map_err(|_| invalid("invalid reflog zone"))?;
        Ok(Self {
            old,
            new,
            name: name.into(),
            email: email.into(),
            seconds: seconds
                .parse()
                .map_err(|_| invalid("invalid reflog date"))?,
            zone: hhmm / 100 * 60 + hhmm % 100,
            message: format!("{message}\n"),
        })
    }
}

struct Records {
    hash: HashKind,
    refs: BTreeMap<String, (u64, Option<Value>)>,
    logs: BTreeMap<(String, Reverse<u64>), Option<Log>>,
}

impl Records {
    fn new(hash: HashKind) -> Self {
        Self {
            hash,
            refs: BTreeMap::new(),
            logs: BTreeMap::new(),
        }
    }

    fn finish_snapshot(&mut self) -> io::Result<()> {
        self.refs.retain(|_, (_, value)| value.is_some());
        self.logs.retain(|_, value| value.is_some());
        if self.value("HEAD").is_none() {
            return Err(invalid("missing reftable HEAD"));
        }
        for (name, (_, value)) in &self.refs {
            if matches!(value, Some(Value::Symbolic(_))) {
                self.resolve(name)?;
            }
        }
        Ok(())
    }

    fn value(&self, name: &str) -> Option<String> {
        match self.refs.get(name)?.1.as_ref()? {
            Value::Direct(id, _) => Some(id.to_string()),
            Value::Symbolic(target) => Some(format!("ref: {target}")),
        }
    }

    fn resolve(&self, name: &str) -> io::Result<ResolvedRef> {
        resolve_with(self.hash, name, |name| Ok(self.value(name)))
    }

    fn movements<'a>(
        &'a self,
        name: &'a str,
    ) -> impl DoubleEndedIterator<Item = (Reverse<u64>, &'a Log)> + 'a {
        self.logs
            .range((name.to_owned(), Reverse(u64::MAX))..=(name.to_owned(), Reverse(0)))
            .filter_map(|((_, sequence), value)| {
                let log = value.as_ref()?;
                // All-zero pairs are Git's empty-log markers, not movements.
                (!log.old.is_zero() || !log.new.is_zero()).then_some((*sequence, log))
            })
    }

    fn log(&self, name: &str) -> io::Result<String> {
        let mut out = String::new();
        for (_, log) in self.movements(name).rev() {
            let zone = log.zone.unsigned_abs();
            let sign = if log.zone < 0 { '-' } else { '+' };
            let message = log.message.strip_suffix('\n').unwrap_or(&log.message);
            if message.contains(['\n', '\r']) {
                return Err(invalid("unsupported multi-line reflog message"));
            }
            writeln!(
                out,
                "{} {} {} <{}> {} {sign}{:02}{:02}\t{message}",
                log.old,
                log.new,
                log.name,
                log.email,
                log.seconds,
                zone / 60,
                zone % 60
            )
            .unwrap();
            if out.len() > 16 * 1024 * 1024 {
                return Err(invalid("oversized reflog"));
            }
        }
        Ok(out)
    }
}

// Iterate the merged snapshot once. A deleted ref can still have a live
// log, and native pseudo-refs need not appear under refs/ at all.
pub(crate) fn visit_roots(
    repo: &Repository,
    mut visit: impl FnMut(&str, ObjectId, bool) -> io::Result<()>,
) -> io::Result<()> {
    let records = Stack::read(repo)?.records;
    let store = repo.objects();
    for (name, (_, value)) in &records.refs {
        let id = match value {
            Some(Value::Direct(id, peeled)) => {
                if let Some(expected) = peeled {
                    if repo.peel(*id, store.read(id)?)?.0 != *expected || id == expected {
                        return Err(invalid("invalid reftable peeled target"));
                    }
                }
                *id
            }
            Some(Value::Symbolic(_)) => match records.resolve(name)?.id {
                Some(id) => id,
                None if name == "HEAD" => continue,
                None => return Err(invalid("dangling symbolic reference during maintenance")),
            },
            None => return Err(changed()),
        };
        visit(name, id, false)?;
    }
    for ((name, _), log) in records.logs {
        let log = log.ok_or_else(changed)?;
        for id in [log.old, log.new] {
            if !id.is_zero() {
                visit(&name, id, true)?;
            }
        }
    }
    Ok(())
}

// Native writers do not take cogit's object-store guard. Hold their
// manifest lock across the final inventory comparison and object swap.
pub(crate) fn with_manifest_lock<T>(
    repo: &Repository,
    verify: impl FnOnce(&std::path::Path) -> io::Result<()>,
    publish: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    let lock = RefLock::lock_path(repo, "reftable/tables.list", false)?;
    verify(&repo.git_dir().join("reftable/tables.list.lock"))?;
    if !lock.owns_lock()? || lock.file.metadata()?.len() != 0 {
        return Err(changed());
    }
    publish()
}

pub(super) fn read_value(repo: &Repository, name: &str) -> io::Result<Option<String>> {
    validate(name)?;
    Ok(Stack::read(repo)?.records.value(name))
}

pub(super) fn resolve(repo: &Repository, name: &str) -> io::Result<ResolvedRef> {
    Stack::read(repo)?.records.resolve(name)
}

pub(super) fn names(repo: &Repository, prefix: &str) -> io::Result<Vec<String>> {
    Ok(Stack::read(repo)?
        .records
        .refs
        .into_keys()
        .filter(|n| n.starts_with(prefix))
        .collect())
}

pub(super) fn log(repo: &Repository, name: &str) -> io::Result<String> {
    Stack::read(repo)?.records.log(name)
}

// Expiry selects positions in the same oldest-first view used by the files
// policy. Map them back to immutable keys while holding the manifest lock.
pub(super) fn expire(
    repo: &Repository,
    inspection: &crate::gc::Maintenance,
    name: &str,
    expected: &str,
    expired: &[usize],
) -> io::Result<()> {
    let writer = Writer::acquire(repo)?;
    let lock = repo.git_dir().join("reftable/tables.list.lock");
    inspection.recheck(repo, &BTreeSet::from([lock.clone()]))?;
    if writer.base.records.log(name)? != expected {
        return Err(changed());
    }
    let mut delta = Records::new(repo.hash_kind());
    let mut selected = expired.iter().copied().peekable();
    let mut total = 0;
    for (i, (key, _)) in writer.base.records.movements(name).rev().enumerate() {
        total += 1;
        if selected.next_if_eq(&i).is_some() {
            delta.logs.insert((name.to_owned(), key), None);
        }
    }
    if delta.logs.len() != expired.len() || expired.is_empty() {
        return Err(changed());
    }
    let next = writer.base.max.checked_add(1).ok_or_else(changed)?;
    if total == expired.len() {
        // Git distinguishes an empty log from an absent one (reflog exists).
        let zero = repo.hash_kind().zero();
        delta.logs.insert(
            (name.to_owned(), Reverse(next)),
            Some(Log {
                old: zero,
                new: zero,
                name: String::new(),
                email: String::new(),
                seconds: 0,
                zone: 0,
                message: String::new(),
            }),
        );
    }
    let bytes = codec::encode(&delta, next, next)?;
    writer.publish_checked(bytes, next, next, false, |file| {
        let staged = repo.git_dir().join("reftable").join(file);
        inspection.recheck(repo, &BTreeSet::from([lock, staged]))
    })
}

pub(super) fn preview(repo: &Repository, before: &Values, after: &Values) -> io::Result<()> {
    check_unlocked(repo, "reftable/tables.list")?;
    let stack = Stack::read(repo)?;
    stack
        .delta(repo, before, after, "ref transaction")
        .map(drop)
}

impl Stack {
    fn delta(
        &self,
        repo: &Repository,
        before: &Values,
        after: &Values,
        message: &str,
    ) -> io::Result<Records> {
        if before.keys().ne(after.keys()) {
            return Err(invalid("inconsistent reftable update"));
        }
        let index = self
            .max
            .checked_add(1)
            .ok_or_else(|| invalid("reftable update index exhausted"))?;
        let mut delta = Records::new(repo.hash_kind());
        let mut names: BTreeSet<_> = self.records.refs.keys().cloned().collect();
        let mut affected = BTreeSet::from(["HEAD".to_owned()]);
        for (name, old) in before {
            validate(name)?;
            if &self.records.value(name) != old {
                return Err(changed());
            }
            let new = after.get(name).ok_or_else(changed)?;
            if new == old {
                continue;
            }
            let value = match new {
                Some(raw) => {
                    names.insert(name.clone());
                    if let Some(target) = raw.strip_prefix("ref: ") {
                        validate(target)?;
                        if target == "HEAD" {
                            return Err(invalid("invalid symbolic target"));
                        }
                        Some(Value::Symbolic(target.into()))
                    } else {
                        let id = repo
                            .hash_kind()
                            .parse(raw)
                            .map_err(|_| invalid("invalid reftable object ID"))?;
                        let object = repo.objects().read(&id)?;
                        if (name == "HEAD" || name.starts_with("refs/heads/"))
                            && !matches!(object, Object::Commit(_))
                        {
                            return Err(invalid("expected commit for branch"));
                        }
                        let peeled = if matches!(object, Object::Tag(_)) {
                            Some(repo.peel(id, object)?.0)
                        } else {
                            None
                        };
                        Some(Value::Direct(id, peeled))
                    }
                }
                None => {
                    if name == "HEAD" {
                        return Err(invalid("cannot delete HEAD"));
                    }
                    names.remove(name);
                    // Git removes the branch log with the branch. Mask each
                    // historical key until all older tables are compacted.
                    for key in self.records.logs.keys().filter(|(n, _)| n == name) {
                        delta.logs.insert(key.clone(), None);
                    }
                    None
                }
            };
            delta.refs.insert(name.clone(), (index, value));
        }
        // A reversible branch rename creates and deletes the same direct tip
        // in one transaction. Keep the original history under the new name.
        for (src, old) in before {
            if !src.starts_with("refs/heads/") || old.is_none() || after[src].is_some() {
                continue;
            }
            if let Some((dst, _)) = after
                .iter()
                .find(|(n, v)| n.starts_with("refs/heads/") && before[*n].is_none() && *v == old)
            {
                for ((_, seq), log) in self.records.logs.iter().filter(|((n, _), _)| n == src) {
                    delta.logs.insert((dst.clone(), *seq), log.clone());
                }
            }
        }
        // Table names are byte-exact, even on a case-insensitive volume.
        if names
            .iter()
            .any(|n| n.match_indices('/').any(|(i, _)| names.contains(&n[..i])))
        {
            return Err(invalid("conflicting reftable ref names"));
        }
        affected.extend(before.keys().cloned());
        for name in affected {
            let old = self.records.resolve(&name)?;
            let new = resolve_with(repo.hash_kind(), &name, |n| {
                Ok(after
                    .get(n)
                    .cloned()
                    .unwrap_or_else(|| self.records.value(n)))
            })?;
            if !names.contains(&name) || (old.id == new.id && !delta.refs.contains_key(&name)) {
                continue;
            }
            let from = old.id.unwrap_or_else(|| repo.hash_kind().zero());
            let to = new.id.unwrap_or_else(|| repo.hash_kind().zero());
            if from.is_zero() && to.is_zero() {
                continue;
            }
            let message = if name == "HEAD" && message == "switch" {
                format!(
                    "checkout: moving from {} to {}",
                    old.target().trim_start_matches("refs/heads/"),
                    new.target().trim_start_matches("refs/heads/")
                )
            } else {
                format!("cogit: {message}")
            };
            delta
                .logs
                .insert((name, Reverse(index)), Some(Log::new(from, to, &message)?));
        }
        Ok(delta)
    }
}

impl Writer<'_> {
    pub fn preflight(&self, before: &Values, after: &Values) -> io::Result<()> {
        self.base
            .delta(self.repo, before, after, "ref transaction")
            .map(drop)
    }

    pub fn check(&self, resolved: &ResolvedRef) -> io::Result<()> {
        if self.base.records.resolve(&resolved.chain[0])? != *resolved {
            return Err(changed());
        }
        Ok(())
    }

    pub fn commit(self, before: &Values, after: &Values, action: &str) -> io::Result<()> {
        let delta = self.base.delta(self.repo, before, after, action)?;
        if delta.refs.is_empty() {
            return Ok(());
        }
        let index = self.base.max + 1;
        self.publish(codec::encode(&delta, index, index)?, index, index, false)
    }

    pub fn update(
        self,
        before: &ResolvedRef,
        new: Option<ObjectId>,
        deref: bool,
    ) -> io::Result<()> {
        self.check(before)?;
        let values = before.values();
        let mut after = values.clone();
        let name = if deref {
            before.target()
        } else {
            &before.chain[0]
        };
        after.insert(name.into(), new.map(|id| id.to_string()));
        self.commit(&values, &after, "update-ref")
    }
}

impl Repository {
    /// List all live names below refs/, resolving aliases within the same
    /// table snapshot even when a concurrent writer replaces the manifest.
    pub fn show_refs(&self) -> io::Result<String> {
        let mut out = String::new();
        if self.reftable()? {
            let records = Stack::read(self)?.records;
            for name in records.refs.keys().filter(|n| n.starts_with("refs/")) {
                if let Some(id) = records.resolve(name)?.id {
                    writeln!(out, "{id} {name}").unwrap();
                }
            }
        } else {
            for name in self.ref_names("refs")? {
                if let Some(id) = self.resolve_ref(&name)?.id {
                    writeln!(out, "{id} {name}").unwrap();
                }
            }
        }
        Ok(out)
    }

    /// Discard exactly one movement, not the current ref or any other log.
    pub fn delete_reflog_entry(&self, selector: &str) -> io::Result<()> {
        let bad = || invalid("expected a reftable reflog entry such as HEAD@{1}");
        let (spec, suffix) = selector.split_once("@{").ok_or_else(bad)?;
        let index = suffix
            .strip_suffix('}')
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(bad)?;
        let name = reflog::log_name(spec)?;
        let writer = Writer::acquire(self)?;
        let (key, _) = writer
            .base
            .records
            .movements(&name)
            .nth(index)
            .ok_or_else(bad)?;
        let mut delta = Records::new(self.hash_kind());
        delta.logs.insert((name, key), None);
        let next = writer.base.max.checked_add(1).ok_or_else(bad)?;
        writer.publish(codec::encode(&delta, next, next)?, next, next, false)
    }

    /// Low-level symbolic write. Like update-ref, this does not check out files.
    pub fn set_symbolic_ref(&self, name: &str, target: &str) -> io::Result<()> {
        validate(name)?;
        validate(target)?;
        let writer = Writer::acquire(self)?;
        let before = writer.base.records.resolve(name)?.values();
        let mut after = before.clone();
        after.insert(name.into(), Some(format!("ref: {target}")));
        writer.commit(&before, &after, "symbolic-ref")
    }

    pub fn delete_ref(&self, name: &str, expected: ObjectId) -> io::Result<()> {
        self.hash_kind().check(expected)?;
        let before = self.resolve_ref(name)?;
        if name == "HEAD" || before.id != Some(expected) {
            return Err(changed());
        }
        Writer::acquire(self)?.update(&before, None, false)
    }

    pub fn update_no_deref(
        &self,
        name: &str,
        id: ObjectId,
        expected: Option<ObjectId>,
    ) -> io::Result<()> {
        self.hash_kind().check(id)?;
        if let Some(old) = expected {
            self.hash_kind().check(old)?;
        }
        let before = self.resolve_ref(name)?;
        if before.id != expected {
            return Err(changed());
        }
        Writer::acquire(self)?.update(&before, Some(id), false)
    }
}
