//! Conservative mark and repack for isolated lab repositories. Never expire a
//! commit, tag, reflog or operation. No live loose file or pack is unlinked.
mod inventory;
mod publish;
mod roots;

use crate::index::invalid;
use crate::object::{Object, ObjectId};
use crate::pack;
use crate::repository::Repository;
use inventory::{bytes, changed, inventory, Inventory};
use publish::Staged;
use rustix::fs::{flock, open, FlockOperation, Mode, OFlags};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;

pub(crate) type Roots = BTreeSet<(ObjectId, Option<&'static str>)>;

fn guard(repo: &Repository, operation: FlockOperation) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let path = repo.git_dir().join("objects");
    let dir = File::from(open(&path, flags, Mode::empty())?);
    flock(&dir, operation)
        .map_err(|e| io::Error::other(format!("object store busy; retry later: {e}")))?;
    // A process can be suspended between open and flock across an exchange.
    let current = fs::symlink_metadata(path)?;
    let locked = dir.metadata()?;
    if current.dev() != locked.dev() || current.ino() != locked.ino() {
        return Err(changed());
    }
    Ok(dir)
}

/// Cooperating commands acquire this before taking any workspace locks.
pub fn shared_guard(repo: &Repository) -> io::Result<File> {
    guard(repo, FlockOperation::NonBlockingLockShared)
}

struct Plan {
    keep: BTreeSet<ObjectId>,
    garbage: BTreeSet<ObjectId>,
}

fn mark(repo: &Repository, files: &Inventory) -> io::Result<Plan> {
    let mut roots = roots::collect(repo, files)?;
    let mut graph = BTreeMap::new();
    let mut add = |id: ObjectId, object: Object| {
        let mut edges = Vec::new();
        match &object {
            Object::Blob(_) => (),
            Object::Tree(tree) => {
                edges.extend(tree.entries().iter().map(|e| (e.id, e.mode.kind())))
            }
            Object::Commit(commit) => {
                roots.insert((id, None));
                edges.push((commit.tree(), "tree"));
                edges.extend(commit.parents().iter().map(|&p| (p, "commit")));
            }
            Object::Tag(tag) => {
                roots.insert((id, None));
                edges.push((tag.target(), tag.target_kind()));
            }
        }
        graph.insert(id, (object.kind(), edges));
    };
    // Parse each packed copy while its pack is loaded; a lookup by ID would
    // load and verify the entire pack again for every object.
    pack::visit(repo, &mut add)?;
    let store = repo.objects();
    for id in pack::loose_ids(repo)? {
        // A corrupt loose copy must stop collection even when also packed.
        add(id, store.read(&id)?);
    }
    let check = |id: &ObjectId, want: Option<&str>| {
        let (kind, _) = graph
            .get(id)
            .ok_or_else(|| invalid(format!("missing GC object {id}")))?;
        if want.is_some_and(|w| w != *kind) {
            return Err(invalid(format!("invalid GC object type at {id}")));
        }
        Ok(())
    };
    // Check even edges from unreachable trees; damage isn't proof of garbage.
    for (_, edges) in graph.values() {
        for (id, kind) in edges {
            check(id, Some(kind))?;
        }
    }
    let mut todo = Vec::new();
    for (id, expected) in roots {
        check(&id, expected)?;
        todo.push(id);
    }
    let mut keep = BTreeSet::new();
    while let Some(id) = todo.pop() {
        if keep.insert(id) {
            todo.extend(graph[&id].1.iter().map(|(id, _)| *id));
        }
    }
    let garbage = graph.into_keys().filter(|id| !keep.contains(id)).collect();
    Ok(Plan { keep, garbage })
}

/// Expiry needs the same closed-world integrity proof as GC, but never uses
/// the GC root set to decide Git reflog reachability. Keep both guards for
/// the entire transaction, including the final manifest comparison.
pub(crate) struct Maintenance {
    _objects: File,
    workspace: crate::workspace::Guard,
    before: Inventory,
    plan: Plan,
}

impl Maintenance {
    pub(crate) fn inspect(repo: &Repository) -> io::Result<Self> {
        let objects = guard(repo, FlockOperation::NonBlockingLockExclusive)?;
        let workspace = crate::workspace::guard(repo, false)?;
        let before = inventory(repo, None)?;
        if !before
            .get("objects")
            .is_some_and(|s| objects.metadata().is_ok_and(|m| s.matches(&m)))
        {
            return Err(changed());
        }
        if before.contains_key("objects/pack/multi-pack-index") {
            pack::midx::verify(repo)?;
        }
        let plan = mark(repo, &before)?;
        Ok(Self {
            _objects: objects,
            workspace,
            before,
            plan,
        })
    }

    /// Conversion must retain even objects GC would consider disposable.
    pub(crate) fn all_ids(&self) -> BTreeSet<ObjectId> {
        self.plan.keep.union(&self.plan.garbage).copied().collect()
    }

    pub(crate) fn native_roots(
        &self,
        repo: &Repository,
        visit: impl FnMut(&str, ObjectId, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        roots::native(repo, &self.before, visit)
    }

    pub(crate) fn paths(&self) -> BTreeSet<String> {
        self.before.keys().cloned().collect()
    }

    pub(crate) fn recheck(
        &self,
        repo: &Repository,
        owned: &BTreeSet<std::path::PathBuf>,
    ) -> io::Result<()> {
        let held = self.workspace.metadata()?;
        let current = fs::symlink_metadata(repo.git_dir())?;
        if held.dev() != current.dev()
            || held.ino() != current.ino()
            || inventory::inventory_except(repo, |p| owned.contains(p))? != self.before
        {
            return Err(invalid(
                "repository changed during maintenance; inspect before retrying",
            ));
        }
        Ok(())
    }
}

/// Preview never creates lock files or writes a pack. Apply repeats the entire
/// proof rather than trusting a previous preview or a list of IDs from a user.
pub fn run(repo: &Repository, apply: bool) -> io::Result<Vec<u8>> {
    let inspection = Maintenance::inspect(repo)?;
    inspection.recheck(repo, &BTreeSet::new())?;
    let Maintenance {
        before,
        workspace,
        plan,
        ..
    } = &inspection;
    let mut out = Vec::new();
    writeln!(
        out,
        "GC {}: {} protected, {} unreferenced, {} object bytes before",
        if apply { "apply" } else { "preview" },
        plan.keep.len(),
        plan.garbage.len(),
        bytes(before)
    )?;
    for id in &plan.garbage {
        writeln!(out, "unreferenced {id}")?;
    }
    if apply {
        // Git rejects an empty MIDX. Do not silently discard an existing
        // index or publish one referring to retired packs.
        if before.contains_key("objects/pack/multi-pack-index") && plan.keep.is_empty() {
            return Err(invalid(
                "refusing to discard multi-pack-index: no objects would remain",
            ));
        }
        let staged = Staged::prepare(repo, before, &plan.keep)?;
        let retired = staged.publish(repo, workspace, before)?;
        let after = retired.finish(repo, before)?;
        writeln!(
            out,
            "{} object bytes retained; {} bytes reclaimed (net)",
            after,
            i128::from(bytes(before)) - i128::from(after)
        )?;
    } else {
        writeln!(
            out,
            "No changes. Only in an isolated, idle lab repository: cogit gc --apply"
        )?;
    }
    Ok(out)
}
