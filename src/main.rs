mod cmd;

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use cogit::object::id::ObjectId;
use cogit::repository::Repository;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

/// Learn Git's storage format using a separate .cogit directory.
#[derive(Parser)]
#[command(
    name = "cogit",
    version,
    after_help = "Run 'cogit' to see your branch, changes and next steps.\nStart: init → config → track <path> → save <message> → log.\nRun 'cogit config --help' for identity setup.\nBefore saving: cogit context. Before undoing: cogit undo --preview.\n\nComing from Git?\n  git add -N → cogit track (register a new name)\n  git commit -a → cogit save (current tracked changes unless picks exist)\n  git add → cogit pick; git commit → cogit commit (staged content only)"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Args)]
struct Paths {
    /// Select the entire repository when no paths are given.
    #[arg(short = 'A', long)]
    all: bool,
    /// Files or directories, relative to the current directory.
    #[arg(required_unless_present = "all")]
    paths: Vec<PathBuf>,
}

const SAVE_HELP: &str = "Examples:\n  cogit save 'Fix a typo'\n  cogit save 'Update docs' README.md docs/\n\nTrack a new path once. Save reads its current bytes; paths not named in a selective save stay pending.\nAlready used 'pick' or 'add'? Save records the picked versions only. Later edits stay on disk.\nReview 'cogit diff --cached' and 'cogit diff'. Do not mix picks with new registrations or path arguments.";
const COMMIT_HELP: &str = "Example:\n  cogit pick note\n  cogit diff --cached\n  cogit commit 'Record the picked version'\n\nCommit uses the index only. It does not read later edits into the commit.\nFor the track-once workflow, use 'cogit save' instead.";
const IDENTITY_HELP: &str = "Set your identity with 'cogit config user.name' and 'cogit config user.email'.\nGIT_AUTHOR_NAME, GIT_AUTHOR_EMAIL, GIT_COMMITTER_NAME and GIT_COMMITTER_EMAIL override individual settings.";

#[derive(Args)]
struct SaveArgs {
    #[arg(
        required_unless_present = "option_message",
        conflicts_with = "option_message"
    )]
    message: Option<String>,
    #[arg(short = 'm', long = "message", value_name = "MESSAGE")]
    option_message: Option<String>,
}

impl SaveArgs {
    fn text(self) -> String {
        self.message
            .or(self.option_message)
            .expect("clap requires a message")
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Shell {
    Bash,
    Zsh,
}

#[derive(Subcommand)]
enum Command {
    /// Print a completion script for Bash or Zsh; never edit shell files.
    Completions { shell: Shell },
    /// List HEAD and branches of a trusted local bare Git repository.
    LsRemote { peer: PathBuf },
    /// Copy one branch from a trusted local bare Git repository into a new directory.
    Clone {
        peer: PathBuf,
        destination: PathBuf,
        /// Short branch name (default: the peer's symbolic HEAD).
        #[arg(long)]
        branch: Option<String>,
        /// Local ref storage; the object format always matches the peer.
        #[arg(long, value_enum)]
        ref_format: Option<cogit::repository::RefFormat>,
    },
    /// Fetch one branch to refs/remotes/origin/<branch>; do not merge or switch.
    Fetch {
        /// Trusted local bare Git directory, not a URL.
        peer: PathBuf,
        branch: String,
    },
    /// Publish the current local tip to a named branch (create or fast-forward only).
    Push {
        /// Trusted local bare Git directory, not a URL.
        peer: PathBuf,
        /// Destination branch name, without refs/heads/.
        branch: String,
    },
    /// Copy a clean repository to a new directory using the other object format.
    /// Untracked files and local settings stay in the source.
    Convert {
        #[arg(long, value_enum)]
        object_format: cogit::object::HashKind,
        /// A nonexistent directory outside the source, under an existing parent.
        destination: PathBuf,
    },
    /// Initialize or repair .cogit in the current directory.
    Init {
        /// Select storage for a new repository (default: files). Never migrate.
        #[arg(long, value_enum)]
        ref_format: Option<cogit::repository::RefFormat>,
        /// Choose the hash for a new repository (default: sha1). Never convert.
        #[arg(long, value_enum)]
        object_format: Option<cogit::object::HashKind>,
    },
    /// Read or set your identity here or with --global.
    #[command(
        after_help = "Examples:\n  cogit config user.name 'Your Name'\n  cogit config user.email you@example.com\n  cogit config user.name\n  cogit config --list\n  cogit config --unset user.email\n\nUse 'cogit config --global user.name NAME' outside a repository.\nIdentity precedence per field: Git environment variables, .cogit/config, $HOME/.cogitconfig."
    )]
    Config(cmd::config::ConfigArgs),
    /// Start tracking files. Save reads their contents later.
    Track(Paths),
    /// Stop tracking files without deleting them from disk.
    Forget {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Save current tracked changes, optionally limited to specific paths.
    #[command(override_usage = "cogit save <MESSAGE> [PATH]...\n       cogit save -m <MESSAGE>", after_help = format!("{SAVE_HELP}\n\n{IDENTITY_HELP}"))]
    Save {
        #[command(flatten)]
        args: SaveArgs,
        /// Limit this save to the named tracked files or directories.
        #[arg(value_name = "PATH")]
        paths: Vec<PathBuf>,
    },
    /// Replace the last local save with current tracked changes and an optional message.
    #[command(
        after_help = "Without a message, keep the original one. Run 'cogit diff' first: all tracked changes are included. Use only on unpublished, non-merge saves."
    )]
    Amend {
        #[arg(conflicts_with = "option_message")]
        message: Option<String>,
        #[arg(short = 'm', long = "message", value_name = "MESSAGE")]
        option_message: Option<String>,
    },
    /// Undo the last local save without changing working files or tracked names.
    #[command(
        after_help = "Use only on unpublished, non-merge saves. The first save can also be undone. Run 'cogit diff' to review changes before saving again."
    )]
    Unsave,
    /// Apply one commit's change to this branch, preserving the author.
    CherryPick(cmd::replay::Replay),
    /// Replay a linear, unpublished series onto another commit.
    Rebase(cmd::replay::Rebase),
    /// Compatibility: pick the current version for the next commit.
    #[command(hide = true, alias = "add")]
    Pick(Paths),
    /// Undo a pick without changing your working files.
    #[command(hide = true)]
    Unpick(Paths),
    /// Record the index only (compatibility mode).
    #[command(hide = true, after_help = format!("{COMMIT_HELP}\n\n{IDENTITY_HELP}"))]
    Commit(SaveArgs),
    /// List local branches, or create one at HEAD without switching.
    Branch {
        #[arg(required_if_eq("delete", "true"), conflicts_with = "rename")]
        name: Option<String>,
        /// Delete a branch merged into HEAD.
        #[arg(short = 'd', long)]
        delete: bool,
        /// Rename a branch, including the current one.
        #[arg(short='m',long,num_args=2,value_names=["OLD","NEW"], conflicts_with="delete")]
        rename: Vec<String>,
    },
    /// List tags, name a commit or annotate it with -a -m MESSAGE.
    Tag {
        #[arg(required_if_eq("delete", "true"))]
        name: Option<String>,
        #[arg(conflicts_with = "delete")]
        revision: Option<String>,
        /// Write a tag object with your committer identity (requires -m).
        #[arg(short = 'a', long, requires = "message", conflicts_with = "delete")]
        annotate: bool,
        /// Tag message; implies -a. Without a message the tag is lightweight.
        #[arg(short = 'm', long, requires = "name", conflicts_with = "delete")]
        message: Option<String>,
        /// Delete a tag without deleting its commit.
        #[arg(short = 'd', long)]
        delete: bool,
    },
    /// Show ref movements, newest first, or explicitly expire a single log.
    #[command(args_conflicts_with_subcommands = true, disable_help_subcommand = true)]
    Reflog {
        /// HEAD (default), a local branch or a full ref name.
        reference: Option<String>,
        #[command(subcommand)]
        action: Option<ReflogAction>,
    },
    /// Compact the reftable stack, or pack and prune direct loose refs.
    PackRefs {
        /// Include all namespaces (the default).
        #[arg(long)]
        all: bool,
    },
    /// Fast-forward, merge independent paths, or opt into line merging.
    Merge(cmd::merge::Merge),
    /// Find best common ancestors in the commit DAG.
    MergeBase {
        #[arg(long)]
        all: bool,
        left: String,
        right: String,
    },
    /// Replace unmerged stages at one path with a selected resolution.
    Resolve(cmd::merge::Resolve),
    /// Switch to a branch, creating it at the current commit if missing.
    #[command(
        after_help = "Make a first save before creating a branch. Save edits to tracked files before changing branches."
    )]
    Switch { name: String },
    /// Move a tracked file to a new, unused path, preserving local edits.
    Mv {
        source: PathBuf,
        destination: PathBuf,
    },
    /// Restore one file from the index or an earlier save.
    Restore {
        /// Read this version instead of the index.
        #[arg(long)]
        from: Option<String>,
        /// For edited files, approve the exact current blob ID after reviewing diff.
        #[arg(long)]
        expect: Option<ObjectId>,
        path: PathBuf,
    },
    /// Set tracked changes aside locally, leaving untracked files alone.
    Shelve,
    /// Restore the shelf on its original branch and save.
    Unshelve,
    /// Inspect HEAD, next save, pending edits, recent operations and undo readiness.
    Context,
    /// Reverse the last local operation without losing later edits.
    Undo {
        /// List the affected refs, index entries and files without changing anything.
        #[arg(long)]
        preview: bool,
    },
    /// Reapply the last undone operation.
    Redo {
        #[arg(long)]
        preview: bool,
    },
    /// Pack local objects without deleting loose objects or older packs.
    Pack,
    /// Build or verify the optional index across local packs.
    #[command(subcommand)]
    MultiPackIndex(MultiPackAction),
    /// Verify a local pack pair, or all pairs when no path is given.
    VerifyPack {
        /// Show physical offsets, entry sizes, delta bases and chain lengths.
        #[arg(short, long)]
        verbose: bool,
        /// Path to a .idx or .pack file under .cogit/objects/pack.
        index: Option<PathBuf>,
    },
    /// Validate HEAD, refs, the index and reachable loose objects without writing.
    Check {
        /// Also validate all loose objects and report unreferenced ones.
        #[arg(long)]
        full: bool,
    },
    /// Recover files and index after an interrupted worktree operation.
    Recover,
    /// Preview object reclamation. Use only in a quiescent, disposable lab repository.
    Gc {
        /// Repack protected objects and permanently remove unreferenced blobs and trees.
        #[arg(long)]
        apply: bool,
    },
    /// Remove unchanged tracked files from disk and the next save.
    Rm {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Show changes in compact Git format. Run bare cogit for next steps.
    #[command(visible_alias = "st")]
    Status,
    /// Compare tracked files with the last save.
    Diff {
        /// Compare this revision to tracked working files.
        #[arg(conflicts_with = "cached")]
        revision: Option<String>,
        #[arg(long, alias = "staged", hide = true)]
        cached: bool,
        /// Show change codes and paths instead of hunks.
        #[arg(long)]
        name_status: bool,
        /// Choose the line comparison algorithm.
        #[arg(
            long,
            visible_alias = "diff-algorithm",
            value_enum,
            default_value = "myers"
        )]
        algorithm: cogit::delta_diff::Algorithm,
        /// Infer unambiguous moves (identical blobs or at least 50% shared text).
        #[arg(short = 'M', long, visible_alias = "renames")]
        find_renames: bool,
    },
    /// Show one save and its changes relative to its first parent.
    Show {
        /// Commit ID, branch or full ref.
        #[arg(default_value = "HEAD")]
        revision: String,
    },
    /// Trace each saved text line to its original commit, path and line number.
    Blame(cmd::blame::Blame),
    /// Show each reachable commit once, breadth first in parent order.
    #[command(visible_alias = "history")]
    Log {
        /// Starting commit ID, branch or full ref.
        #[arg(default_value = "HEAD")]
        revision: String,
        /// Print only the full ID and first message line.
        #[arg(long)]
        oneline: bool,
        /// Draw parent edges and mark shared history.
        #[arg(long)]
        graph: bool,
        /// Show each child before all its parents.
        #[arg(long)]
        topo_order: bool,
        /// Show first-parent changes to one repository-relative file or directory.
        #[arg(long, conflicts_with = "graph")]
        path: Option<PathBuf>,
        /// Alternative spelling: log [revision] -- <path>.
        #[arg(last = true, conflicts_with_all = ["path", "graph"], value_name = "PATH")]
        trailing_path: Option<PathBuf>,
    },
    /// Build or verify the optional history index.
    #[command(subcommand)]
    CommitGraph(cmd::log::GraphCommand),
    /// Materialize selected directories or restore all skipped files.
    SparseCheckout {
        #[command(subcommand)]
        action: SparseAction,
    },
    /// Store a tree made only from the index and print its ID.
    WriteTree {
        /// Report verified blobs and reused/rebuilt cache-tree nodes on stderr.
        #[arg(long)]
        stats: bool,
    },
    /// Refresh verified stat data or change the physical index layout.
    #[command(group(clap::ArgGroup::new("action").required(true).args(["refresh", "split_index", "no_split_index", "stats", "index_version", "show_index_version"])))]
    UpdateIndex {
        /// Use padded paths (2/3) or compress common prefixes (4).
        #[arg(long, value_parser = clap::value_parser!(u32).range(2..=4))]
        index_version: Option<u32>,
        /// Print the on-disk version, or zero if no index exists.
        #[arg(long)]
        show_index_version: bool,
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        split_index: bool,
        #[arg(long)]
        no_split_index: bool,
        /// Count stat hits and content reads without updating the index.
        #[arg(long)]
        stats: bool,
    },
    /// Inspect paths in the staging area (index).
    LsFiles(cogit::index::ListFiles),
    /// Print the Git blob ID of a file, optionally storing it.
    #[command(visible_alias = "hash")]
    HashObject {
        /// Store the object in the discovered .cogit repository.
        #[arg(short = 'w')]
        write: bool,
        file: PathBuf,
    },
    /// Inspect a stored Git object.
    #[command(visible_alias = "cat")]
    CatFile(CatFileArgs),
    /// Resolve HEAD, a branch, full ref, object ID, HEAD@{n} or branch@{n}.
    #[command(visible_alias = "rev")]
    RevParse { revision: String },
    /// List live refs and their object IDs, excluding HEAD.
    ShowRef,
    /// Read a symbolic reference, or set a reftable symbolic reference.
    SymbolicRef {
        name: String,
        target: Option<String>,
    },
    /// Move a ref only if its current ID matches OLD. Leaves worktree files alone.
    UpdateRef {
        /// HEAD or a full refs/... name.
        name: String,
        /// New ID, or expected old ID when deleting.
        new: ObjectId,
        /// Expected current ID; use forty zeros to require an absent ref.
        #[arg(required_unless_present = "delete")]
        old: Option<ObjectId>,
        /// Delete the named reftable record (not its symbolic target).
        #[arg(short = 'd', long, conflicts_with_all = ["old", "no_deref"])]
        delete: bool,
        /// Replace a symbolic reftable reference itself with a direct ID.
        #[arg(long)]
        no_deref: bool,
    },
    /// Store a commit without moving HEAD. Uses the same identity as commit.
    CommitTree {
        tree: ObjectId,
        /// Parent commit ID (repeat in order for multiple parents).
        #[arg(short = 'p')]
        parents: Vec<ObjectId>,
        /// UTF-8 paragraph (repeatable); without -m, preserve UTF-8 stdin including newlines.
        #[arg(short = 'm')]
        messages: Vec<String>,
    },
    /// List a tree's direct children (mode, type, ID and name).
    #[command(visible_alias = "ls")]
    LsTree {
        /// Use NUL-separated raw names instead of quoted lines.
        #[arg(short = 'z')]
        nul: bool,
        tree: String,
    },
    /// Store a tree from ls-tree records on stdin; print its ID.
    #[command(name = "mktree")]
    MkTree {
        /// Read NUL-separated records with raw names.
        #[arg(short = 'z')]
        nul: bool,
    },
}

#[derive(Subcommand)]
enum SparseAction {
    /// Keep the named tracked directories, hiding other clean files.
    Set {
        /// Collapse fully skipped directories into index tree entries.
        #[arg(long, conflicts_with = "no_sparse_index")]
        sparse_index: bool,
        /// Keep individual skip-worktree entries in the index.
        #[arg(long)]
        no_sparse_index: bool,
        #[arg(required = true)]
        directories: Vec<PathBuf>,
    },
    /// Materialize all skipped files without overwriting new work.
    Disable,
}

#[derive(Subcommand)]
enum ReflogAction {
    /// Delete one reftable log record, leaving the tip unchanged.
    Delete { selector: Option<String> },
    /// Preview expiry in an idle practice repo. Supply at least one Unix cutoff.
    Expire {
        /// HEAD or one local branch.
        reference: Option<String>,
        /// Expire all entries strictly older than this Unix second.
        #[arg(long, value_name = "SECONDS", value_parser = cutoff)]
        expire: Option<u64>,
        /// Also expire older entries with an unreachable old or new commit.
        #[arg(long, value_name = "SECONDS", value_parser = cutoff)]
        expire_unreachable: Option<u64>,
        /// Only enumerate candidates (default).
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        /// Permanently discard the listed movements, not commits or undo records.
        #[arg(long)]
        apply: bool,
    },
}

fn cutoff(raw: &str) -> Result<u64, &'static str> {
    let raw = raw.strip_prefix('@').unwrap_or(raw);
    raw.parse::<i64>()
        .ok()
        .filter(|&n| {
            raw.bytes().all(|b| b.is_ascii_digit())
                && chrono::DateTime::from_timestamp(n, 0).is_some()
        })
        .map(|n| n as u64)
        .ok_or("expected nonnegative Unix seconds")
}

#[derive(Subcommand)]
enum MultiPackAction {
    /// Rebuild from all local pack pairs.
    Write,
    /// Verify all objects and compare their locations with the index.
    Verify,
}

#[derive(Args)]
struct CatFileArgs {
    #[command(flatten)]
    mode: CatFileModeArgs,
    /// Full repository object ID, HEAD, local branch or full ref.
    revision: String,
}

#[derive(Args)]
#[group(required = true, multiple = false)]
struct CatFileModeArgs {
    /// Show the object type.
    #[arg(short = 't')]
    object_type: bool,
    /// Show the uncompressed object size in bytes.
    #[arg(short = 's')]
    size: bool,
    /// Print a blob or commit verbatim, or list a tree's entries.
    #[arg(short = 'p')]
    pretty: bool,
}

fn run(command: Command) -> io::Result<Vec<u8>> {
    // Outlive even the unlocked preparation phase of an explicit-path save.
    let _objects = match &command {
        Command::Init { .. }
        | Command::LsRemote { .. }
        | Command::Clone { .. }
        | Command::Convert { .. }
        | Command::Config(_)
        | Command::Completions { .. }
        | Command::HashObject { write: false, .. }
        | Command::Gc { .. }
        | Command::Reflog {
            action: Some(_), ..
        } => None,
        _ => Some(cogit::gc::shared_guard(&Repository::discover(".")?)?),
    };
    match command {
        Command::LsRemote { peer } => cogit::transport::ls_remote(&peer),
        Command::Clone {
            peer,
            destination,
            branch,
            ref_format,
        } => cogit::transport::clone(&peer, &destination, branch.as_deref(), ref_format),
        Command::Fetch { peer, branch } => {
            cogit::transport::fetch(&Repository::discover(".")?, &peer, &branch)
        }
        Command::Push { peer, branch } => {
            cogit::transport::push(&Repository::discover(".")?, &peer, &branch)
        }
        Command::Convert {
            object_format,
            destination,
        } => cogit::convert::run(&Repository::discover(".")?, &destination, object_format),
        Command::Init {
            ref_format,
            object_format,
        } => Ok(format!("{}\n", cmd::init::init(ref_format, object_format)?).into_bytes()),
        Command::Config(args) => cmd::config::run(args),
        Command::Completions { shell } => {
            let mut out = Vec::new();
            let generator = match shell {
                Shell::Bash => clap_complete::Shell::Bash,
                Shell::Zsh => clap_complete::Shell::Zsh,
            };
            clap_complete::generate(generator, &mut Cli::command(), "cogit", &mut out);
            Ok(out)
        }
        Command::Track(Paths { paths, .. }) => {
            cogit::stage::track(&Repository::discover(".")?, &paths)?;
            Ok(Vec::new())
        }
        Command::Forget { paths } => {
            cogit::stage::forget(&Repository::discover(".")?, &paths)?;
            Ok(Vec::new())
        }
        Command::Pick(Paths { paths, .. }) => {
            cogit::stage::add(&Repository::discover(".")?, &paths)?;
            Ok(Vec::new())
        }
        Command::Unpick(Paths { paths, .. }) => {
            cogit::stage::unpick(&Repository::discover(".")?, &paths)?;
            Ok(Vec::new())
        }
        Command::Reflog { reference, action } => {
            let repo = Repository::discover(".")?;
            let out = match action {
                None => repo.reflog(reference.as_deref().unwrap_or("HEAD"))?,
                Some(ReflogAction::Delete { selector: None }) => repo.reflog("delete")?,
                Some(ReflogAction::Delete {
                    selector: Some(selector),
                }) => {
                    let _objects = cogit::gc::shared_guard(&repo)?;
                    let _guard = cogit::workspace::guard(&repo, false)?;
                    repo.delete_reflog_entry(&selector)?;
                    String::new()
                }
                // Keep the existing short-name display even for a branch named expire.
                Some(ReflogAction::Expire {
                    reference: None,
                    expire: None,
                    expire_unreachable: None,
                    dry_run: false,
                    apply: false,
                }) => repo.reflog("expire")?,
                Some(ReflogAction::Expire {
                    reference: Some(name),
                    expire,
                    expire_unreachable,
                    apply,
                    ..
                }) if expire.is_some() || expire_unreachable.is_some() => repo.expire_reflog(
                    &name,
                    expire.unwrap_or(0),
                    expire_unreachable.unwrap_or(0),
                    apply,
                )?,
                _ => return Err(io::Error::other(
                    "supply one reflog name and --expire or --expire-unreachable with Unix seconds",
                )),
            };
            Ok(out.into_bytes())
        }
        Command::PackRefs { .. } => {
            Repository::discover(".")?.pack_refs()?;
            Ok(Vec::new())
        }
        Command::Tag {
            name,
            revision,
            delete,
            message,
            ..
        } => {
            let repo = Repository::discover(".")?;
            if let Some(name) = name {
                if let Some(text) = message {
                    cogit::branch::annotate(
                        &repo,
                        &name,
                        revision.as_deref(),
                        cmd::commit_tree::committer(&repo)?,
                        text,
                    )?;
                } else {
                    cogit::branch::tag(&repo, &name, revision.as_deref(), delete)?;
                }
                Ok(Vec::new())
            } else {
                Ok(cogit::branch::tags(&repo)?.into_bytes())
            }
        }
        Command::Branch {
            name,
            delete,
            rename,
        } => {
            let repo = Repository::discover(".")?;
            if let [old, new] = rename.as_slice() {
                cogit::branch::edit(&repo, old, Some(new))?;
                return Ok(Vec::new());
            }
            match name {
                Some(name) => {
                    if delete {
                        cogit::branch::edit(&repo, &name, None)?;
                    } else {
                        cogit::branch::create(&repo, &name)?;
                    }
                    Ok(Vec::new())
                }
                None => Ok(cogit::branch::list(&repo)?.into_bytes()),
            }
        }
        Command::Merge(args) => cmd::merge::merge(args),
        Command::MergeBase { all, left, right } => cmd::merge::bases(&left, &right, all),
        Command::Resolve(args) => cmd::merge::resolve(args),
        Command::Switch { name } => {
            use cogit::branch::SwitchResult;
            let action = match cogit::branch::switch(&Repository::discover(".")?, &name)? {
                SwitchResult::Current => "Already on",
                SwitchResult::Created => "Created and switched to",
                SwitchResult::Switched => "Switched to",
            };
            Ok(format!("{action} {name}\n").into_bytes())
        }
        Command::Mv {
            source,
            destination,
        } => {
            cogit::workspace::move_file(&Repository::discover(".")?, &source, &destination)?;
            Ok(Vec::new())
        }
        Command::Restore { path, expect, from } => {
            cogit::workspace::restore_from(
                &Repository::discover(".")?,
                &path,
                expect,
                from.as_deref(),
            )?;
            Ok(Vec::new())
        }
        Command::Context => {
            cogit::workspace::context(&Repository::discover(".")?, cmd::daily::context_changes)
        }
        Command::Undo { preview } => {
            cogit::workspace::replay(&Repository::discover(".")?, false, preview)
        }
        Command::Redo { preview } => {
            cogit::workspace::replay(&Repository::discover(".")?, true, preview)
        }
        Command::Shelve => {
            cogit::workspace::shelve(&Repository::discover(".")?)?;
            Ok(b"Shelved tracked changes. Run 'cogit unshelve' to restore them.\n".to_vec())
        }
        Command::Unshelve => {
            cogit::workspace::unshelve(&Repository::discover(".")?)?;
            Ok(b"Restored tracked changes. Run 'cogit status' to review them.\n".to_vec())
        }
        Command::Pack => cogit::pack::run(&Repository::discover(".")?),
        Command::MultiPackIndex(action) => {
            let repo = Repository::discover(".")?;
            let count = match action {
                MultiPackAction::Write => cogit::pack::midx::write(&repo)?,
                MultiPackAction::Verify => cogit::pack::midx::verify(&repo)?,
            };
            Ok(format!("multi-pack-index: {count} objects\n").into_bytes())
        }
        Command::VerifyPack { verbose, index } => {
            cogit::pack::verify_pack(&Repository::discover(".")?, index.as_deref(), verbose)
        }
        Command::Check { full } => cmd::check::check(full),
        Command::Gc { apply } => cogit::gc::run(&Repository::discover(".")?, apply),
        Command::Recover => {
            let result = cogit::workspace::recover(&Repository::discover(".")?)?;
            Ok(format!("{result}\n").into_bytes())
        }
        Command::Rm { paths } => {
            cogit::stage::rm(&Repository::discover(".")?, &paths)?;
            Ok(Vec::new())
        }
        Command::Save { args, paths } => cmd::daily::save(args.text(), &paths, false),
        Command::Commit(args) => cmd::daily::save(args.text(), &[], true),
        Command::Amend {
            message,
            option_message,
        } => cmd::rewrite::amend(message.or(option_message)),
        Command::Unsave => cmd::rewrite::unsave(),
        Command::CherryPick(args) => cmd::replay::cherry_pick(args),
        Command::Rebase(args) => cmd::replay::rebase(args),
        Command::Show { revision } => cmd::log::show(&revision),
        Command::Blame(args) => cmd::blame::run(args),
        Command::Status => cmd::daily::status(false),
        Command::Diff {
            cached,
            name_status,
            revision,
            algorithm,
            find_renames,
        } => cmd::daily::diff(
            cached,
            name_status,
            revision.as_deref(),
            algorithm,
            find_renames,
        ),
        Command::SparseCheckout { action } => {
            let repo = Repository::discover(".")?;
            let (dirs, layout) = match &action {
                SparseAction::Set {
                    directories,
                    sparse_index,
                    no_sparse_index,
                } => (
                    Some(directories.as_slice()),
                    (*sparse_index || *no_sparse_index).then_some(*sparse_index),
                ),
                SparseAction::Disable => (None, None),
            };
            cogit::index::sparse::set_with_index(&repo, dirs, layout)?;
            Ok(Vec::new())
        }
        Command::WriteTree { stats } => {
            let (id, counts) = cogit::index::write_tree(&Repository::discover(".")?)?;
            if stats {
                eprintln!(
                    "verified={} reused={} rebuilt={}",
                    counts.verified, counts.reused, counts.rebuilt
                );
            }
            Ok(format!("{id}\n").into_bytes())
        }
        Command::UpdateIndex {
            refresh,
            split_index,
            index_version,
            show_index_version,
            stats,
            ..
        } => {
            let repo = Repository::discover(".")?;
            if show_index_version {
                return Ok(format!("{}\n", cogit::index::version(&repo)?).into_bytes());
            }
            if stats {
                let (_, counts) = cogit::index::scan(
                    &repo,
                    &cogit::index::read(&repo)?,
                    &cogit::work::paths(&repo)?,
                )?;
                return Ok(format!(
                    "hits={} reads={} bytes={}\n",
                    counts.hits, counts.reads, counts.bytes
                )
                .into_bytes());
            }
            if let Some(version) = index_version {
                cogit::index::set_version(&repo, version)?;
            } else if refresh {
                cogit::index::refresh(&repo)?;
            } else {
                cogit::index::set_split(&repo, split_index)?;
            }
            Ok(Vec::new())
        }
        Command::LsFiles(options) => options.run(&Repository::discover(".")?),
        Command::Log {
            revision,
            oneline,
            graph,
            topo_order,
            path,
            trailing_path,
        } => cmd::log::log(
            &revision,
            oneline,
            graph,
            topo_order,
            path.or(trailing_path).as_deref(),
        ),
        Command::CommitGraph(command) => cmd::log::commit_graph(command),
        Command::RevParse { revision } => {
            let (id, _) = Repository::discover(".")?.revision(&revision)?;
            Ok(format!("{id}\n").into_bytes())
        }
        Command::ShowRef => Ok(Repository::discover(".")?.show_refs()?.into_bytes()),
        Command::SymbolicRef { name, target } => {
            let repo = Repository::discover(".")?;
            if let Some(target) = target {
                let _guard = cogit::workspace::guard(&repo, false)?;
                repo.set_symbolic_ref(&name, &target)?;
                return Ok(Vec::new());
            }
            let resolved = repo.resolve_ref(&name)?;
            if resolved.target() == name {
                return Err(io::Error::other("not a symbolic reference"));
            }
            Ok(format!("{}\n", resolved.target()).into_bytes())
        }
        Command::UpdateRef {
            name,
            new,
            old,
            delete,
            no_deref,
        } => {
            let repo = Repository::discover(".")?;
            repo.hash_kind().check(new)?;
            let expected = old
                .map(|id| repo.hash_kind().check(id))
                .transpose()?
                .filter(|id| !id.is_zero());
            let _guard = cogit::workspace::guard(&repo, false)?;
            if delete {
                repo.delete_ref(&name, new)?;
            } else if no_deref {
                repo.update_no_deref(&name, new, expected)?;
            } else {
                repo.update_ref(&name, new, expected)?;
            }
            Ok(Vec::new())
        }
        Command::HashObject { write, file } => {
            Ok(format!("{}\n", cmd::hash_object::hash_object(&file, write)?).into_bytes())
        }
        Command::CommitTree {
            tree,
            parents,
            messages,
        } => {
            let id = cmd::commit_tree::commit_tree(tree, parents, messages)?;
            Ok(format!("{id}\n").into_bytes())
        }
        Command::LsTree { tree, nul } => cmd::tree::ls_tree(&tree, nul),
        Command::MkTree { nul } => Ok(format!("{}\n", cmd::tree::mk_tree(nul)?).into_bytes()),
        Command::CatFile(args) => {
            let mode = if args.mode.object_type {
                cmd::cat_file::CatFileMode::Type
            } else if args.mode.size {
                cmd::cat_file::CatFileMode::Size
            } else {
                cmd::cat_file::CatFileMode::Pretty
            };
            cmd::cat_file::cat_file(&args.revision, mode)
        }
    }
}

fn grouped_help(cli: &clap::Command) -> String {
    use std::fmt::Write as _;
    let mut groups = [String::new(), String::new(), String::new(), String::new()];
    for sub in cli.get_subcommands().filter(|c| !c.is_hide_set()) {
        let name = sub.get_name();
        let group = match name {
            "write-tree" | "ls-files" | "hash-object" | "cat-file" | "rev-parse" | "show-ref"
            | "commit-tree" | "ls-tree" | "mktree" | "pack" | "verify-pack" => 1,
            "check" | "recover" | "gc" | "convert" | "update-ref" | "symbolic-ref"
            | "completions" => 2,
            "ls-remote" | "fetch" | "clone" | "push" => 3,
            _ => 0,
        };
        let out = &mut groups[group];
        write!(out, "  {name:16}  {}", sub.get_about().unwrap()).unwrap();
        for alias in sub.get_visible_aliases() {
            write!(out, " [alias: {alias}]").unwrap();
        }
        out.push('\n');
    }
    let [daily, learning, maintenance, transfers] = groups;
    format!("{}\n\nUsage: cogit [COMMAND]\n\nDaily work:\n{daily}\nLearning Git storage:\n{learning}\nLocal transfers (trusted bare Git directories only):\n{transfers}\nMaintenance:\n{maintenance}\nHelp: cogit help <command> | -h, --help | -V, --version\n\n{}\n",cli.get_about().unwrap(),cli.get_after_help().unwrap())
}

fn main() -> ExitCode {
    let cli = Cli::command();
    let help = grouped_help(&cli);
    let mut matches = cli.override_help(help).get_matches();
    let args = Cli::from_arg_matches_mut(&mut matches).unwrap_or_else(|e| e.exit());
    let result = match args.command {
        Some(command) => run(command),
        None => cmd::daily::status(true),
    };
    let output = match result {
        Ok(output) => output,
        Err(error) => {
            eprintln!("cogit: {error}");
            if error.kind() == io::ErrorKind::NotFound {
                eprintln!("Check the path or revision and run 'cogit --help' for usage.");
            }
            return ExitCode::FAILURE;
        }
    };
    match io::stdout().lock().write_all(&output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cogit: could not write output: {error}");
            ExitCode::FAILURE
        }
    }
}
