//! Replay trees, never edit old commits. Keep one original checkout until
//! the complete new tip is ready. A conflict therefore has nothing to roll back.
mod interactive;
use super::{commit_tree, merge};
use clap::{Args, ValueEnum};
use cogit::index::{self, Snapshot, Stages};
use cogit::object::{commit::Commit, Object, ObjectId};
use cogit::repository::Repository;
use cogit::workspace::Workspace;
use cogit::{snapshot, work};
pub use interactive::Rebase;
use interactive::{Options, Phase, Step};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;

const STATE: &str = "replay-state";
#[derive(Clone, Copy, ValueEnum)]
enum Side {
    Ours,
    Theirs,
    Delete,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("step").required(true).args(["revision","resume","abort"])))]
pub struct Replay {
    /// Commit to pick, or new base for a local linear branch.
    revision: Option<String>,
    /// Resume a stopped patch or retry publication.
    #[arg(long = "continue")]
    resume: bool,
    /// Discard the pending plan, keeping the original checkout.
    #[arg(long)]
    abort: bool,
    /// Choose a side for all conflicts in this patch (ours = new base).
    #[arg(long, requires = "resume", value_enum)]
    take: Option<Side>,
    /// For one conflict, use bytes and mode from a separate working file.
    #[arg(long, requires = "resume", conflicts_with = "take")]
    file: Option<PathBuf>,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Plan {
    action: String,
    branch: String,
    original: String,
    parent: String,
    // Newest first: pop the oldest pending commit.
    pending: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interactive: Option<Phase>,
    ready: bool,
}
fn invalid(msg: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg)
}
fn parse(text: &str) -> io::Result<ObjectId> {
    text.parse().map_err(|_| invalid("bad replay object ID"))
}
fn commit(repo: &Repository, id: ObjectId) -> io::Result<Commit> {
    match repo.objects().read(&id)? {
        Object::Commit(c) => Ok(c),
        _ => Err(invalid("replay requires a commit")),
    }
}

impl Plan {
    fn start(
        repo: &Repository,
        ws: &Workspace<'_>,
        action: &str,
        revision: &str,
        interactive: bool,
    ) -> io::Result<Self> {
        let tip = ws.head.local_tip()?;
        let (onto, _) = repo.peeled_revision(revision)?;
        let mut pending = Vec::new();
        let parent = if action == "cherry-pick" {
            if commit(repo, onto)?.parents().len() > 1 {
                return Err(invalid("cannot cherry-pick a merge without a mainline"));
            }
            pending.push(Step::Pick(onto.to_string()));
            tip
        } else {
            // Walk the target DAG once, then stop at the first common commit
            // on our strictly linear, unpublished side.
            let mut upstream = HashSet::new();
            let mut todo = vec![onto];
            while let Some(id) = todo.pop() {
                if upstream.insert(id) {
                    todo.extend(commit(repo, id)?.parents());
                }
            }
            let mut current = tip;
            while !upstream.contains(&current) {
                pending.push(Step::Pick(current.to_string()));
                let c = commit(repo, current)?;
                let [parent] = c.parents() else {
                    return Err(invalid(
                        "rebase needs a shared ancestor and a linear local series",
                    ));
                };
                current = *parent;
            }
            if interactive && pending.is_empty() {
                return Err(invalid("no local commits to edit"));
            }
            if !interactive && current == onto {
                return Err(invalid("already based on that commit"));
            }
            onto
        };
        Ok(Self {
            action: action.to_owned(),
            branch: ws.head.target().to_owned(),
            original: tip.to_string(),
            parent: parent.to_string(),
            pending,
            interactive: None,
            ready: false,
        })
    }
    fn save(&self, repo: &Repository, create: bool) -> io::Result<()> {
        super::state::save(repo, STATE, self, create)
    }
    fn read(repo: &Repository, action: &str) -> io::Result<Self> {
        let plan: Plan = super::state::read(repo, STATE)?;
        let hash = repo.hash_kind();
        hash.parse(&plan.original)?;
        hash.parse(&plan.parent)?;
        for step in &plan.pending {
            hash.parse(step.id())?;
        }
        if let Some(Phase::Editing(tree)) = &plan.interactive {
            hash.parse(tree)?;
        }
        if plan.action != action
            || plan.ready != plan.pending.is_empty()
            || matches!(plan.interactive, Some(Phase::Editing(_)))
                && !matches!(plan.pending.last(), Some(Step::Edit(_)))
            || plan.interactive.is_some() && action != "rebase"
            || plan.interactive.is_none()
                && plan.pending.iter().any(|s| !matches!(s, Step::Pick(_)))
        {
            return Err(invalid("wrong command or inconsistent pending replay"));
        }
        Ok(plan)
    }
}

fn resolve(
    repo: &Repository,
    stages: Stages,
    options: &Replay,
    allow: bool,
) -> io::Result<Result<Snapshot, String>> {
    let conflicts = stages
        .keys()
        .filter(|(_, n)| *n != 0)
        .map(|(p, _)| p)
        .collect::<std::collections::BTreeSet<_>>();
    let mut resolved = Snapshot::new();
    for ((path, n), entry) in &stages {
        if *n == 0 {
            resolved.insert(path.clone(), *entry);
        }
    }
    if conflicts.is_empty() {
        return Ok(Ok(resolved));
    }
    if !allow || options.take.is_none() && options.file.is_none() {
        return Ok(Err(conflicts
            .iter()
            .map(|p| format!("{:?}", String::from_utf8_lossy(p)))
            .collect::<Vec<_>>()
            .join(", ")));
    }
    if let Some(path) = &options.file {
        if conflicts.len() != 1 {
            return Err(invalid("--file requires exactly one conflict"));
        }
        let source = work::relative(repo, path)?;
        let (entry, blob) =
            work::file(repo, &source)?.ok_or_else(|| invalid("resolution file missing"))?;
        repo.objects().write_blob(&blob)?;
        resolved.insert((*conflicts.first().unwrap()).clone(), entry);
    } else {
        let stage = match options.take.unwrap() {
            Side::Ours => 2,
            Side::Theirs => 3,
            Side::Delete => 0,
        };
        for path in conflicts {
            if let Some(file) = stages.get(&(path.clone(), stage)) {
                resolved.insert(path.clone(), *file);
            }
        }
    }
    index::validate(&resolved)?;
    Ok(Ok(resolved))
}

// Keep the existing history policy and the single-ID stdout contract. This
// commit can still be private if a later step conflicts or the user aborts.
fn report_empty(action: &str, patch: &str, result: ObjectId) {
    let _ = writeln!(
        io::stderr(),
        "cogit: {action}: {patch} produced an empty commit ({result}) in the replay plan"
    );
}

impl Plan {
    /// Replay as far as the next edit or conflict without touching the checkout.
    fn apply(
        &mut self,
        repo: &Repository,
        options: &Replay,
        recorded: bool,
    ) -> io::Result<Option<Vec<u8>>> {
        let action = self.action.as_str();
        let mut allow = options.resume && !matches!(self.interactive, Some(Phase::Running));
        let mut parent = parse(&self.parent)?;
        while let Some(step) = self.pending.last() {
            let id = parse(step.id())?;
            let patch = commit(repo, id)?;
            // As in Git's interactive sequencer, preserve an unchanged prefix,
            // including the original committer and ID, even with a new identity.
            if self.interactive.is_some()
                && matches!(step, Step::Pick(_))
                && patch.parents() == [parent]
            {
                parent = id;
                self.parent = id.to_string();
                self.pending.pop();
                continue;
            }
            if patch.parents().len() > 1 {
                return Err(invalid("replaying a merge is not supported"));
            }
            let base = snapshot::from_tip(repo, patch.parents().first().copied())?;
            let ours = snapshot::from_commit(repo, parent)?;
            let theirs = snapshot::from_tree(repo, patch.tree())?;
            let stages = merge::combine_lines(repo, &base, &ours, &theirs)?;
            let files = match resolve(repo, stages, options, allow)? {
                Ok(files) => files,
                Err(paths) => {
                    if self.interactive.is_some() {
                        self.interactive = Some(Phase::Conflict);
                    }
                    self.save(repo, !recorded)?;
                    return Err(io::Error::other(format!("{action} conflict in {paths}; checkout unchanged. Use cogit {action} --continue --take ours|theirs|delete, --continue --file PATH, or --abort")));
                }
            };
            let tree = snapshot::write_tree(repo, &files)?;
            let (parents, source, empty) = match step {
                Step::Edit(_) => return self.stop_edit(repo, tree).map(Some),
                Step::Fixup(_) => {
                    let previous = commit(repo, parent)?;
                    // A fixup replaces the preceding commit, not its child.
                    let empty = match previous.parents().first() {
                        Some(id) => commit(repo, *id)?.tree() == tree,
                        None => files.is_empty(),
                    };
                    (previous.parents().to_vec(), previous, empty)
                }
                Step::Pick(_) => (vec![parent], patch, files == ours),
            };
            let next = Commit::new(
                tree,
                parents,
                source.author().clone(),
                commit_tree::committer(repo)?,
                source.message().to_vec(),
            )?;
            parent = repo.objects().write(&Object::Commit(next))?;
            if empty {
                report_empty(action, step.id(), parent);
            }
            self.parent = parent.to_string();
            self.pending.pop();
            // Checkpoint explicit choices before attempting the following patch.
            if allow && self.interactive.is_some() {
                self.interactive = Some(Phase::Running);
                if !self.pending.is_empty() {
                    self.save(repo, false)?;
                }
            }
            allow = false;
        }
        Ok(None)
    }
}

pub fn cherry_pick(options: Replay) -> io::Result<Vec<u8>> {
    run("cherry-pick", options, Options::default())
}

pub fn rebase(options: Rebase) -> io::Result<Vec<u8>> {
    run("rebase", options.replay, options.interactive)
}

fn run(action: &str, options: Replay, edit: Options) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let resuming = options.abort || options.resume;
    let ws = if resuming {
        Workspace::resume_replay(&repo)?
    } else {
        Workspace::begin(&repo)?
    };
    let mut plan = if let Some(spec) = &options.revision {
        Plan::start(&repo, &ws, action, spec, edit.plan || edit.todo.is_some())?
    } else {
        Plan::read(&repo, action)?
    };
    let marker = repo.git_dir().join(STATE);
    let head = ws.head.local_tip()?;
    if ws.head.target() != plan.branch {
        return Err(invalid("branch changed during replay"));
    }
    let resolution = options.take.is_some() || options.file.is_some();
    if plan.ready && resolution {
        return Err(invalid(
            "resolution already saved; retry --continue without --file or --take",
        ));
    }
    if edit.message.is_some() && !matches!(plan.interactive, Some(Phase::Editing(_))) {
        return Err(invalid("--split and --message require an edit stop"));
    }
    let published = plan.ready && head == parse(&plan.parent)?;
    // Legacy replay abort only forgets its conflict. Interactive state can
    // also contain private commits; never discard that progress on drift.
    if !published
        && head != parse(&plan.original)?
        && (!options.abort || plan.interactive.is_some())
    {
        return Err(invalid("HEAD changed during replay; review the new tip"));
    }
    if options.abort || published {
        if plan.interactive.is_some() {
            if published && options.abort {
                return Err(invalid(
                    "already published; use --continue to finish, then undo",
                ));
            }
            ws.discard_replay()?;
        } else {
            fs::remove_file(marker)?;
        }
        return Ok(if published {
            b"Replay was already published. Use cogit undo to reverse it.\n".to_vec()
        } else {
            b"Discarded replay plan; no working files changed.\n".to_vec()
        });
    }
    ws.ensure_clean()?;
    if edit.plan {
        return plan.list(&repo);
    }
    if let Some(path) = &edit.todo {
        plan.reorder(&repo, path)?;
    }
    let recorded = resuming || plan.interactive.is_some();
    if resolution && matches!(plan.interactive, Some(Phase::Running | Phase::Editing(_))) {
        return Err(invalid("--take and --file require a conflict stop"));
    }
    if let Some(Phase::Editing(tree)) = &plan.interactive {
        let tree = parse(tree)?;
        if let Some(stop) = edit.edit(&repo, &mut plan, tree)? {
            return Ok(stop);
        }
        if !plan.pending.is_empty() {
            plan.save(&repo, false)?;
        }
    }
    if let Some(stop) = plan.apply(&repo, &options, recorded)? {
        return Ok(stop);
    }
    let parent = parse(&plan.parent)?;
    if plan.interactive.is_some() && head == parent {
        // Unchanged order and metadata can reproduce the exact original ID.
        // Do not create a fictitious undo operation or ambiguous ready state.
        ws.discard_replay()?;
        return Ok(format!("{parent}\n").into_bytes());
    }
    if recorded {
        plan.ready = true;
        plan.save(&repo, false)?;
    }
    ws.replay_checkout(parent, action)?;
    if recorded {
        let _guard = Workspace::resume_replay(&repo)?;
        if Plan::read(&repo, action)? == plan {
            fs::remove_file(marker)?;
        }
    }
    Ok(format!("{parent}\n").into_bytes())
}
