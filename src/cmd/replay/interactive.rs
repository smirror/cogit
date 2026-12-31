//! Edit a private chain of trees. Neither a stopped patch nor a partial split
//! is ever installed in HEAD, the index or the worktree.
use super::{commit, commit_tree, invalid, parse, Plan, Replay};
use clap::Args;
use cogit::index::{self, Snapshot};
use cogit::object::{commit::Commit, Object, ObjectId};
use cogit::repository::Repository;
use cogit::{snapshot, work};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[derive(Args)]
#[command(
    after_help = "Save 'cogit rebase --plan BASE' to a new untracked file named todo. Keep the header and every ID exactly once. Reorder lines or change pick to fixup (fold into the previous commit) or edit (pause to split or reword). Start with 'cogit rebase BASE --todo todo --unpublished'. No editor or shell is run. The original checkout stays in place until the entire series is ready."
)]
pub struct Rebase {
    #[command(flatten)]
    pub(super) replay: Replay,
    #[command(flatten)]
    pub(super) interactive: Options,
}

#[derive(Args, Default)]
pub(super) struct Options {
    /// Print the editable todo for this revision without starting a replay.
    #[arg(long, requires = "revision", conflicts_with = "todo")]
    pub plan: bool,
    /// Read an edited plan from a regular file inside this worktree.
    #[arg(long, requires_all = ["revision", "unpublished"], value_name = "FILE")]
    pub todo: Option<PathBuf>,
    /// Confirm the entire local series is unpublished. cogit cannot verify this.
    #[arg(long, requires = "todo")]
    unpublished: bool,
    /// At edit, commit a proper subset of the remaining paths and pause again.
    #[arg(long, requires = "message", conflicts_with_all = ["take", "file"], num_args = 1.., value_name = "PATH")]
    split: Vec<PathBuf>,
    /// At edit, set the message for this part or for all remaining changes.
    #[arg(short, long, requires = "resume", conflicts_with_all = ["take", "file"])]
    pub message: Option<String>,
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) enum Step {
    Edit(String),
    Fixup(String),
    // Older cherry-pick and linear rebase records contain just the ID.
    #[serde(untagged)]
    Pick(String),
}
impl Step {
    pub fn id(&self) -> &str {
        match self {
            Self::Pick(id) | Self::Edit(id) | Self::Fixup(id) => id,
        }
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) enum Phase {
    Running,
    Conflict,
    // Full resolved tree, pinned even if the resolution file disappears.
    Editing(String),
}

impl Plan {
    fn header(&self) -> String {
        format!(
            "# rebase {} {} onto {}",
            self.branch, self.original, self.parent
        )
    }

    pub(super) fn list(&self, repo: &Repository) -> io::Result<Vec<u8>> {
        let mut text = self.header();
        text.push('\n');
        for step in self.pending.iter().rev() {
            let id = step.id();
            let patch = commit(repo, parse(id)?)?;
            let subject = patch.message().split(|&b| b == b'\n').next().unwrap();
            text.push_str(&format!(
                "pick {id} # {:?}\n",
                String::from_utf8_lossy(subject)
            ));
        }
        Ok(text.into_bytes())
    }

    pub(super) fn reorder(&mut self, repo: &Repository, path: &Path) -> io::Result<()> {
        let (_, blob) = work::file(repo, &work::relative(repo, path)?)?
            .ok_or_else(|| invalid("missing rebase todo file"))?;
        let text =
            std::str::from_utf8(blob.content()).map_err(|_| invalid("expected UTF-8 todo"))?;
        let mut lines = text.lines();
        if text.contains('\0') || lines.next() != Some(&self.header()) {
            return Err(invalid(
                "invalid or stale todo header; regenerate with --plan",
            ));
        }
        let mut expected: HashSet<_> = self.pending.iter().map(Step::id).collect();
        let mut steps = Vec::new();
        for line in lines {
            let mut fields = line.split_whitespace();
            let Some(verb) = fields.next() else { continue };
            if verb.starts_with('#') {
                continue;
            }
            let id = fields.next().ok_or_else(|| invalid("missing todo ID"))?;
            if fields.next().is_some_and(|s| s != "#") || !expected.remove(id) {
                return Err(invalid(
                    "expected a unique, full local commit ID and optional # comment",
                ));
            }
            steps.push(match verb {
                "pick" => Step::Pick(id.to_owned()),
                "edit" => Step::Edit(id.to_owned()),
                "fixup" if !steps.is_empty() => Step::Fixup(id.to_owned()),
                "fixup" => return Err(invalid("fixup needs a previous todo commit")),
                _ => return Err(invalid("expected pick, edit or fixup in todo")),
            });
        }
        if !expected.is_empty() {
            return Err(invalid(
                "incomplete todo; keep every local commit exactly once",
            ));
        }
        steps.reverse();
        self.pending = steps;
        self.interactive = Some(Phase::Running);
        self.save(repo, true)
    }

    pub(super) fn stop_edit(&mut self, repo: &Repository, tree: ObjectId) -> io::Result<Vec<u8>> {
        let current = snapshot::from_commit(repo, parse(&self.parent)?)?;
        let target = snapshot::from_tree(repo, tree)?;
        let paths = current.keys().chain(target.keys()).collect::<BTreeSet<_>>();
        let mut out = format!(
            "Editing {}; checkout unchanged. Remaining paths (from repository root):\n",
            self.pending.last().unwrap().id()
        );
        for path in paths {
            if current.get(path) != target.get(path) {
                out.push_str(&format!("  {:?}\n", OsStr::from_bytes(path)));
            }
        }
        out.push_str("Use cogit rebase --continue --split PATH... -m MESSAGE for a subset, --continue [-m MESSAGE] for the remainder, or --abort.\n");
        self.interactive = Some(Phase::Editing(tree.to_string()));
        self.save(repo, false)?;
        Ok(out.into_bytes())
    }
}

impl Options {
    pub(super) fn edit(
        &self,
        repo: &Repository,
        plan: &mut Plan,
        tree: ObjectId,
    ) -> io::Result<Option<Vec<u8>>> {
        let step = plan
            .pending
            .last()
            .ok_or_else(|| invalid("missing edit step"))?;
        let patch = commit(repo, parse(step.id())?)?;
        let message = match &self.message {
            None => patch.message().to_vec(),
            Some(text) => {
                if text.trim().is_empty() {
                    return Err(invalid("expected a nonempty message"));
                }
                commit_tree::validate_git_text(text.as_bytes())?;
                let mut bytes = text.as_bytes().to_vec();
                if !bytes.ends_with(b"\n") {
                    bytes.push(b'\n');
                }
                bytes
            }
        };
        let parent = parse(&plan.parent)?;
        let target = snapshot::from_tree(repo, tree)?;
        let mut files = snapshot::from_commit(repo, parent)?;
        let next_tree = if self.split.is_empty() {
            tree
        } else {
            self.select(repo, &mut files, &target)?;
            snapshot::write_tree(repo, &files)?
        };
        plan.parent = if patch.parents() == [parent]
            && patch.tree() == next_tree
            && message == patch.message()
        {
            step.id().to_owned()
        } else {
            let next = Commit::new(
                next_tree,
                vec![parent],
                patch.author().clone(),
                commit_tree::committer(repo)?,
                message,
            )?;
            let id = repo.objects().write(&Object::Commit(next))?;
            if self.split.is_empty() && files == target {
                super::report_empty(&plan.action, step.id(), id);
            }
            id.to_string()
        };
        if !self.split.is_empty() {
            return plan.stop_edit(repo, tree).map(Some);
        }
        plan.pending.pop();
        plan.interactive = Some(Phase::Running);
        Ok(None)
    }

    fn select(&self, repo: &Repository, files: &mut Snapshot, target: &Snapshot) -> io::Result<()> {
        for input in &self.split {
            let path = work::relative(repo, input)?;
            if files.get(&path) == target.get(&path) {
                return Err(invalid(
                    "--split requires distinct remaining changed file paths",
                ));
            }
            if let Some(entry) = target.get(&path) {
                files.insert(path, *entry);
            } else {
                files.remove(&path);
            }
        }
        if files == target {
            return Err(invalid("leave at least one change for --continue"));
        }
        index::validate(files)
    }
}
