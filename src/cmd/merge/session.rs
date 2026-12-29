//! The worktree stays at ours until all paths have a resolution. Each
//! transition records both legal index fingerprints *before* the rename.
use super::{
    branch, commit_tree, index, snapshot, Movement, ObjectId, Repository, Snapshot, Workspace,
};
use crate::cmd::state;
use cogit::{index::Stages, work, workspace::merge_guard};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::PathBuf};

const STATE: &str = "merge-state";
#[derive(Serialize, Deserialize, PartialEq)]
struct Session {
    branch: String,
    ours: String,
    source: String,
    theirs: String,
    before: String,
    after: String,
    aborting: bool,
    /// The merge commit is durable before we restore the original index.
    ready: Option<String>,
}

fn fingerprint(repo: &Repository, stages: &Stages) -> io::Result<String> {
    if stages.values().any(|f| f.intent) {
        return Err(io::Error::other("unexpected intent-to-add during merge"));
    }
    Ok(repo
        .hash_kind()
        .digest(&index::list_stages(stages, true, true)?)
        .to_string())
}
fn stage_zero(files: &Snapshot) -> Stages {
    files.iter().map(|(p, f)| ((p.clone(), 0), *f)).collect()
}
pub(super) fn resolved(stages: Stages) -> io::Result<Snapshot> {
    let mut out = Snapshot::new();
    for ((path, n), entry) in stages {
        if n != 0 {
            return Err(io::Error::other(
                "unresolved merge; inspect ls-files --stage and use resolve",
            ));
        }
        out.insert(path, entry);
    }
    index::validate(&out)?;
    Ok(out)
}
impl Session {
    fn transition(
        &mut self,
        repo: &Repository,
        from: &Stages,
        to: &Stages,
        create: bool,
    ) -> io::Result<()> {
        self.before = fingerprint(repo, from)?;
        self.after = fingerprint(repo, to)?;
        state::save(repo, STATE, self, create)?;
        if from != to {
            index::replace_stages(repo, from, to)?;
        }
        Ok(())
    }
    fn current(&self, repo: &Repository) -> io::Result<Stages> {
        let stages = index::read_stages(repo)?;
        let id = fingerprint(repo, &stages)?;
        if id != self.before && id != self.after {
            return Err(io::Error::other(
                "index changed during merge; preserve merge-state",
            ));
        }
        Ok(stages)
    }
    fn check_head(&self, repo: &Repository) -> io::Result<bool> {
        // Validate even fields not selected by this transition (e.g. abort).
        for value in [&self.ours, &self.theirs, &self.before, &self.after]
            .into_iter()
            .chain(&self.ready)
        {
            repo.hash_kind().parse(value)?;
        }
        let head = repo.resolve_ref("HEAD")?;
        let id = head.local_tip()?.to_string();
        if head.target() == self.branch {
            if id == self.ours {
                return Ok(false);
            }
            if self.ready.as_ref() == Some(&id) {
                return Ok(true);
            }
        }
        Err(io::Error::other("HEAD changed during merge"))
    }
    fn source(&self, repo: &Repository) -> io::Result<cogit::refs::ResolvedRef> {
        let source = branch::resolve(repo, &self.source)?;
        if source.id.map(|id| id.to_string()).as_ref() != Some(&self.theirs) {
            return Err(io::Error::other("merge source changed; use merge --abort"));
        }
        Ok(source)
    }
}

pub(super) fn stop(
    repo: &Repository,
    ws: Workspace<'_>,
    name: &str,
    theirs: ObjectId,
    stages: Stages,
) -> io::Result<Vec<u8>> {
    if !index::skipped(repo)?.is_empty() {
        return Err(io::Error::other("disable sparse checkout before merging"));
    }
    let mut session = Session {
        branch: ws.head.target().into(),
        ours: ws.head.local_tip()?.to_string(),
        source: name.into(),
        theirs: theirs.to_string(),
        before: String::new(),
        after: String::new(),
        aborting: false,
        ready: None,
    };
    let from = stage_zero(&ws.index);
    let _guard = ws.into_merge_guard();
    session.transition(repo, &from, &stages, true)?;
    Err(io::Error::other("merge conflict; inspect ls-files --stage, resolve each path, then merge --continue or merge --abort"))
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Side {
    Ours,
    Theirs,
    Delete,
}
#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("resolution").required(true).args(["take","file"])))]
pub struct Resolve {
    path: PathBuf,
    #[arg(long, value_enum)]
    take: Option<Side>,
    /// Read bytes and executable mode from a separate file.
    #[arg(long)]
    file: Option<PathBuf>,
}
pub fn resolve(args: Resolve) -> io::Result<Vec<u8>> {
    let repo = Repository::discover(".")?;
    let _guard = merge_guard(&repo)?;
    let mut session: Session = state::read(&repo, STATE)?;
    if session.aborting {
        return Err(io::Error::other("interrupted abort; use merge --abort"));
    }
    if session.check_head(&repo)? || session.ready.is_some() {
        return Err(io::Error::other(
            "merge already resolved; use merge --continue",
        ));
    }
    session.source(&repo)?;
    let from = session.current(&repo)?;
    let path = work::relative(&repo, &args.path)?;
    let mut to = from.clone();
    to.retain(|(p, n), _| *n == 0 || *p != path);
    if to.len() == from.len() {
        return Err(io::Error::other("not an unmerged path"));
    }
    let entry = match args.take {
        Some(Side::Delete) => None,
        Some(side) => from
            .get(&(path.clone(), if matches!(side, Side::Ours) { 2 } else { 3 }))
            .copied(),
        None => {
            let source = work::relative(&repo, args.file.as_deref().unwrap())?;
            let (item, blob) = work::file(&repo, &source)?
                .ok_or_else(|| io::Error::other("missing resolution file"))?;
            repo.objects().write_blob(&blob)?;
            Some(item)
        }
    };
    if let Some(file) = entry {
        to.insert((path, 0), file);
    }
    session.transition(&repo, &from, &to, false)?;
    Ok(Vec::new())
}

pub(super) fn finish(repo: &Repository, abort: bool) -> io::Result<Vec<u8>> {
    let guard = merge_guard(repo)?;
    let mut session: Session = state::read(repo, STATE)?;
    let marker = repo.git_dir().join(STATE);
    if session.check_head(repo)? {
        fs::remove_file(marker)?;
        return Ok(b"Merge already published; use undo to reverse it.\n".to_vec());
    }
    let current = session.current(repo)?;
    let ours = repo.hash_kind().parse(&session.ours)?;
    let original = stage_zero(&snapshot::from_commit(repo, ours)?);
    if session.aborting && !abort {
        return Err(io::Error::other("interrupted abort; use merge --abort"));
    }
    if abort {
        session.aborting = true;
        session.transition(repo, &current, &original, false)?;
        fs::remove_file(marker)?;
        return Ok(b"Merge aborted; working files unchanged.\n".to_vec());
    }
    let source = session.source(repo)?;
    let id = if let Some(id) = &session.ready {
        repo.hash_kind().parse(id)?
    } else {
        if current == original && fingerprint(repo, &current)? != session.after {
            return Err(io::Error::other(
                "interrupted before conflict publication; use merge --abort",
            ));
        }
        let tree = snapshot::write_tree(repo, &resolved(current.clone())?)?;
        let id = commit_tree::create(
            repo,
            tree,
            vec![ours, source.id.unwrap()],
            vec![format!("Merge branch '{}'", session.source)],
        )?;
        session.ready = Some(id.to_string());
        id
    };
    session.transition(repo, &current, &original, false)?;
    drop(guard);
    let ws = Workspace::resume_merge(repo)?;
    if state::read::<Session>(repo, STATE)? != session || session.check_head(repo)? {
        return Err(io::Error::other("merge changed before checkout"));
    }
    ws.checkout(Movement::Advance(id, &source))?;
    let _guard = merge_guard(repo)?;
    if state::read::<Session>(repo, STATE)? == session {
        fs::remove_file(marker)?;
    }
    Ok(format!("Merged {id}\n").into_bytes())
}
