//! Explicit single-log maintenance, never part of append, GC or undo. The
//! policy consumes movements and commit IDs, not file paths or lock names.
use super::*;
use crate::gc::Maintenance;
use std::collections::BTreeSet;

struct Cutoffs {
    all: u64,
    unreachable: u64,
}

impl Cutoffs {
    fn reason(&self, e: &Entry<'_>, live: &BTreeSet<ObjectId>) -> Option<&'static str> {
        if e.seconds < self.all {
            Some("age")
        } else if e.seconds < self.unreachable
            && [e.old, e.new]
                .iter()
                .any(|id| !id.is_zero() && !live.contains(id))
        {
            Some("unreachable")
        } else {
            None
        }
    }
}

// A branch is measured from its own tip, HEAD from all current refs (not
// reflogs, the operation cursor, shadowed packed entries or detached HEAD).
fn reachable(repo: &Repository, roots: &[String]) -> io::Result<BTreeSet<ObjectId>> {
    let mut pending = Vec::new();
    for name in roots {
        let (id, object) = repo.peeled_revision(name)?;
        if matches!(object, Object::Commit(_)) {
            pending.push(id);
        }
    }
    let mut live = BTreeSet::new();
    let store = repo.objects();
    while let Some(id) = pending.pop() {
        if live.insert(id) {
            let Object::Commit(commit) = store.read(&id)? else {
                return Err(invalid("expected commit in reflog ancestry"));
            };
            pending.extend(commit.parents());
        }
    }
    Ok(live)
}

impl Repository {
    /// Strict Unix-second cutoffs. Zero disables that policy. Preview and
    /// apply each compute a new plan under the same exclusive guards.
    pub fn expire_reflog(
        &self,
        spec: &str,
        all: u64,
        unreachable: u64,
        apply: bool,
    ) -> io::Result<String> {
        self.expire_plan(spec, all, unreachable, apply, true)
    }

    fn expire_plan(
        &self,
        spec: &str,
        all: u64,
        unreachable: u64,
        apply: bool,
        prepare: bool,
    ) -> io::Result<String> {
        use std::fmt::Write;
        let inspection = Maintenance::inspect(self)?;
        let tables = self.reftable()?;
        let name = branch_log(self, spec)?;
        let tip = self.resolve_ref(&name)?;
        if tip.id.is_none() || (name != "HEAD" && tip.target() != name) {
            return Err(invalid(
                "expiry requires a live HEAD or direct local branch",
            ));
        }
        let data = read_log(self, &name)?;
        let entries = parse(self.hash_kind(), &data)?;
        let cutoffs = Cutoffs { all, unreachable };
        let roots = if unreachable <= all {
            Vec::new()
        } else {
            let refs = self.ref_names("refs")?;
            if refs.iter().any(|n| n.starts_with("refs/replace/")) {
                return Err(invalid("cannot prove reachability with replacement refs"));
            }
            if name == "HEAD" {
                refs
            } else {
                vec![name.clone()]
            }
        };
        let live = reachable(self, &roots)?;
        let mut candidates = String::new();
        let mut keep = String::new();
        let mut count = 0;
        let mut expired = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            if let Some(reason) = cutoffs.reason(e, &live) {
                let index = entries.len() - 1 - i;
                writeln!(
                    candidates,
                    "expire {spec}@{{{index}}} {} {} {} {reason}\t{}",
                    e.old, e.new, e.seconds, e.message
                )
                .unwrap();
                count += 1;
                if tables && apply {
                    expired.push(i);
                }
            } else if !tables {
                keep.push_str(e.raw);
            }
        }
        if apply && count != 0 {
            if tables {
                reftable::expire(self, &inspection, &name, &data, &expired)?;
            } else {
                let mut names = BTreeSet::from(["packed-refs".to_owned(), name.clone()]);
                names.extend(self.resolve_ref("HEAD")?.chain);
                names.extend(roots);
                // Native pack-refs prunes empty directories. Only a real rewrite
                // needs those parents for native locks. After making them, start
                // a fresh inspection rather than excluding subtrees from recheck.
                let missing_parent = |n: &String| matches!(path_parent(self, n, false), Err(e) if e.kind() == ErrorKind::NotFound);
                if prepare && names.iter().any(missing_parent) {
                    inspection.recheck(self, &BTreeSet::new())?;
                    for n in &names {
                        path_parent(self, n, true)?;
                    }
                    drop(inspection);
                    return self.expire_plan(spec, all, unreachable, apply, false);
                }
                rewrite::replace(self, &inspection, &name, &names, &data, &keep)?;
            }
        } else {
            inspection.recheck(self, &BTreeSet::new())?;
        }
        let mode = if apply { "apply" } else { "dry-run" };
        Ok(format!(
            "Reflog {name} {mode}: {count} of {} entries\n{candidates}",
            entries.len()
        ))
    }
}
