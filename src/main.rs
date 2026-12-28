mod cmd;

use clap::{Args, Parser, Subcommand};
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
    after_help = "Run 'cogit' to see your branch, changes and next steps.\nStart: init → config → pick <path> → save <message> → log.\nRun 'cogit config --help' for identity setup.\nOnly listed commands are currently implemented."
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

#[derive(Subcommand)]
enum Command {
    /// Initialize or repair .cogit in the current directory.
    Init,
    /// Read or set user.name and user.email for this repository.
    #[command(
        after_help = "Examples:\n  cogit config user.name 'Your Name'\n  cogit config user.email you@example.com\n  cogit config user.name\n  cogit config --list\n  cogit config --unset user.email\n\nSettings live in .cogit/config. Git identity environment variables override them."
    )]
    Config(cmd::config::ConfigArgs),
    /// Pick the current version of each path for the next save, including deletions.
    #[command(visible_alias = "add")]
    Pick(Paths),
    /// Undo a pick without changing your working files.
    Unpick(Paths),
    /// Save only picked changes. Edits made after picking stay on disk.
    #[command(
        visible_alias = "commit",
        override_usage = "cogit save <MESSAGE>\n       cogit save -m <MESSAGE>",
        after_help = "Example: cogit save 'Fix a typo'\nSet your identity once per repository:\n  cogit config user.name 'Your Name'\n  cogit config user.email you@example.com\nGIT_AUTHOR_NAME, GIT_AUTHOR_EMAIL, GIT_COMMITTER_NAME and GIT_COMMITTER_EMAIL\noverride individual settings.\n\nUse 'cogit pick <path>' and review with 'cogit diff --cached'.\n'cogit commit -m <message>' and 'cogit save -m <message>' also work."
    )]
    Save {
        #[arg(
            required_unless_present = "option_message",
            conflicts_with = "option_message"
        )]
        message: Option<String>,
        #[arg(short = 'm', long = "message", value_name = "MESSAGE")]
        option_message: Option<String>,
    },
    /// List local branches, or create one at HEAD without switching.
    Branch { name: Option<String> },
    /// Fast-forward or merge independent path changes from a local branch.
    Merge { name: String },
    /// Switch to a branch, creating it at the current commit if missing.
    #[command(
        after_help = "Make a first save before creating a branch. Pick and save edits to tracked files before changing branches."
    )]
    Switch { name: String },
    /// Restore a named tracked file from the index; never removes untracked files.
    Restore {
        /// For edited files, approve the exact current blob ID after reviewing diff.
        #[arg(long)]
        expect: Option<ObjectId>,
        path: PathBuf,
    },
    /// Recover files and index after an interrupted worktree operation.
    Recover,
    /// Remove unchanged tracked files and pick their deletion.
    Rm {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Show staged (left), unstaged (right) and untracked (??) paths.
    #[command(visible_alias = "st")]
    Status,
    /// Compare index to worktree, or HEAD to index with --cached.
    Diff {
        #[arg(long, visible_alias = "staged")]
        cached: bool,
        #[arg(long)]
        name_status: bool,
    },
    /// Show each reachable commit once, breadth first in parent order.
    #[command(visible_alias = "history")]
    Log {
        /// Starting commit ID, branch or full ref.
        #[arg(default_value = "HEAD")]
        revision: String,
        /// Print only the full ID and first message line.
        #[arg(long)]
        oneline: bool,
    },
    /// Store a tree made only from the index and print its ID.
    WriteTree,
    /// Inspect paths in the staging area (index).
    LsFiles {
        /// Include mode, object ID and stage.
        #[arg(short = 's', long)]
        stage: bool,
        /// Print raw paths separated by NUL.
        #[arg(short = 'z')]
        nul: bool,
    },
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
    /// Resolve HEAD, a local branch, full ref or full object ID.
    #[command(visible_alias = "rev")]
    RevParse { revision: String },
    /// Move a loose ref only if its current ID matches OLD. Leaves worktree files alone.
    UpdateRef {
        /// HEAD or a full refs/... name.
        name: String,
        new: ObjectId,
        /// Expected current ID; use forty zeros to require an absent ref.
        old: ObjectId,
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

#[derive(Args)]
struct CatFileArgs {
    #[command(flatten)]
    mode: CatFileModeArgs,
    /// Full SHA-1 object ID, HEAD, local branch or full ref.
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
    match command {
        Command::Init => Ok(format!("{}\n", cmd::init::init()?).into_bytes()),
        Command::Config(args) => cmd::config::run(args),
        Command::Pick(Paths { paths, .. }) => {
            cogit::stage::add(&Repository::discover(".")?, &paths)?;
            Ok(Vec::new())
        }
        Command::Unpick(Paths { paths, .. }) => {
            cogit::stage::unpick(&Repository::discover(".")?, &paths)?;
            Ok(Vec::new())
        }
        Command::Branch { name } => {
            let repo = Repository::discover(".")?;
            match name {
                Some(name) => {
                    cogit::branch::create(&repo, &name)?;
                    Ok(Vec::new())
                }
                None => Ok(cogit::branch::list(&repo)?.into_bytes()),
            }
        }
        Command::Merge { name } => cmd::merge::merge(&name),
        Command::Switch { name } => {
            use cogit::branch::SwitchResult;
            let action = match cogit::branch::switch(&Repository::discover(".")?, &name)? {
                SwitchResult::Current => "Already on",
                SwitchResult::Created => "Created and switched to",
                SwitchResult::Switched => "Switched to",
            };
            Ok(format!("{action} {name}\n").into_bytes())
        }
        Command::Restore { path, expect } => {
            cogit::workspace::restore(&Repository::discover(".")?, &path, expect)?;
            Ok(Vec::new())
        }
        Command::Recover => {
            let result = cogit::workspace::recover(&Repository::discover(".")?)?;
            Ok(format!("{result}\n").into_bytes())
        }
        Command::Rm { paths } => {
            cogit::stage::rm(&Repository::discover(".")?, &paths)?;
            Ok(Vec::new())
        }
        Command::Save {
            message,
            option_message,
        } => cmd::daily::commit(message.or(option_message).expect("clap requires a message")),
        Command::Status => cmd::daily::status(false),
        Command::Diff {
            cached,
            name_status,
        } => cmd::daily::diff(cached, name_status),
        Command::WriteTree => {
            let repo = Repository::discover(".")?;
            let id = cogit::snapshot::write_tree(&repo, &cogit::index::read(&repo)?)?;
            Ok(format!("{id}\n").into_bytes())
        }
        Command::LsFiles { stage, nul } => {
            let entries = cogit::index::read(&Repository::discover(".")?)?;
            cogit::index::listing(&entries, stage, nul)
        }
        Command::Log { revision, oneline } => cmd::log::log(&revision, oneline),
        Command::RevParse { revision } => {
            let (id, _) = Repository::discover(".")?.revision(&revision)?;
            Ok(format!("{id}\n").into_bytes())
        }
        Command::UpdateRef { name, new, old } => {
            let expected = (old.as_bytes() != &[0; 20]).then_some(old);
            let repo = Repository::discover(".")?;
            let _guard = cogit::workspace::guard(&repo, false)?;
            repo.update_ref(&name, new, expected)?;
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

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Some(command) => run(command),
        None => cmd::daily::status(true),
    };
    let output = match result {
        Ok(output) => output,
        Err(error) => {
            eprintln!("cogit: {error}");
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
