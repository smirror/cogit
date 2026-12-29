//! Replay trees, never edit old commits. Keep one original checkout until
//! the complete new tip is ready. A conflict therefore has nothing to roll back.
use super::{commit_tree, merge};
use clap::{Args, ValueEnum};
use cogit::index::{self, Snapshot, Stages};
use cogit::object::{commit::Commit, Object, ObjectId};
use cogit::repository::Repository;
use cogit::workspace::Workspace;
use cogit::{snapshot, work};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind};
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
    /// Resume the stopped patch using an explicit conflict resolution.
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
    pending: Vec<String>,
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
    ) -> io::Result<Self> {
        let tip = ws.head.local_tip()?;
        let (onto, _) = repo.peeled_revision(revision)?;
        let mut pending = Vec::new();
        let parent = if action == "cherry-pick" {
            if commit(repo, onto)?.parents().len() > 1 {
                return Err(invalid("cannot cherry-pick a merge without a mainline"));
            }
            pending.push(onto.to_string());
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
                pending.push(current.to_string());
                let c = commit(repo, current)?;
                let [parent] = c.parents() else {
                    return Err(invalid(
                        "rebase needs a shared ancestor and a linear local series",
                    ));
                };
                current = *parent;
            }
            if current == onto {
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
            ready: false,
        })
    }
    fn save(&self, repo: &Repository, create: bool) -> io::Result<()> {
        super::state::save(repo, STATE, self, create)
    }
    fn read(repo: &Repository, action: &str) -> io::Result<Self> {
        let plan: Plan = super::state::read(repo, STATE)?;
        if plan.action != action || plan.ready != plan.pending.is_empty() {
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

pub fn run(action: &str, options: Replay) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let resuming = options.abort || options.resume;
    let ws = if resuming {
        Workspace::resume_replay(&repo)?
    } else {
        Workspace::begin(&repo)?
    };
    let mut plan = if let Some(spec) = &options.revision {
        Plan::start(&repo, &ws, action, spec)?
    } else {
        Plan::read(&repo, action)?
    };
    let marker = repo.git_dir().join(STATE);
    let head = ws.head.local_tip()?;
    if ws.head.target() != plan.branch {
        return Err(invalid("branch changed during replay"));
    }
    if plan.ready && (options.take.is_some() || options.file.is_some()) {
        return Err(invalid(
            "resolution already saved; retry --continue without --file or --take",
        ));
    }
    if plan.ready && head == parse(&plan.parent)? {
        fs::remove_file(marker)?;
        return Ok(b"Replay was already published. Use cogit undo to reverse it.\n".to_vec());
    }
    if options.abort {
        fs::remove_file(marker)?;
        return Ok(b"Discarded replay plan; no working files changed.\n".to_vec());
    }
    if head != parse(&plan.original)? {
        return Err(invalid(
            "HEAD changed during replay; abort and review the new tip",
        ));
    }
    ws.ensure_clean()?;
    let mut allow = options.resume;
    let mut parent = parse(&plan.parent)?;
    while let Some(id) = plan.pending.last() {
        let patch = commit(&repo, parse(id)?)?;
        if patch.parents().len() > 1 {
            return Err(invalid("replaying a merge is not supported"));
        }
        let base = snapshot::from_tip(&repo, patch.parents().first().copied())?;
        let ours = snapshot::from_commit(&repo, parent)?;
        let theirs = snapshot::from_tree(&repo, patch.tree())?;
        let stages = merge::combine_lines(&repo, &base, &ours, &theirs)?;
        let files = match resolve(&repo, stages, &options, allow)? {
            Ok(files) => files,
            Err(paths) => {
                plan.save(&repo, !resuming)?;
                return Err(io::Error::other(format!("{action} conflict in {paths}; checkout unchanged. Use cogit {action} --continue --take ours|theirs|delete, --continue --file PATH, or --abort")));
            }
        };
        allow = false;
        let tree = snapshot::write_tree(&repo, &files)?;
        let next = Commit::new(
            tree,
            vec![parent],
            patch.author().clone(),
            commit_tree::committer(&repo)?,
            patch.message().to_vec(),
        )?;
        parent = repo.objects().write(&Object::Commit(next))?;
        plan.parent = parent.to_string();
        plan.pending.pop();
    }
    if resuming {
        plan.ready = true;
        plan.save(&repo, false)?;
    }
    ws.replay_checkout(parent, action)?;
    if resuming {
        let _guard = Workspace::resume_replay(&repo)?;
        if Plan::read(&repo, action)? == plan {
            fs::remove_file(marker)?;
        }
    }
    Ok(format!("{parent}\n").into_bytes())
}
