use std::fs::{self, File, Metadata};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

const CONFIG: &str = "[core]\n\
    \trepositoryformatversion = 0\n\
    \tfilemode = true\n\
    \tbare = false\n\
    \tlogallrefupdates = true\n";

const DIRECTORIES: &[&str] = &[
    "objects",
    "objects/info",
    "objects/pack",
    "refs",
    "refs/heads",
    "refs/tags",
    "info",
];
const FILES: &[(&str, &str)] = &[
    ("config", CONFIG),
    ("info/exclude", "# Local ignore patterns, one per line.\n"),
    ("HEAD", "ref: refs/heads/main\n"),
];

#[derive(Debug)]
pub struct Repository {
    work_tree: PathBuf,
    git_dir: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub enum InitStatus {
    Created,
    Reinitialized,
}

impl Repository {
    fn at(work_tree: &Path) -> Self {
        Self {
            work_tree: work_tree.to_owned(),
            git_dir: work_tree.join(".cogit"),
        }
    }

    pub fn work_tree(&self) -> &Path {
        &self.work_tree
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// Find the closest .cogit, without falling through a broken inner repository.
    pub fn discover(start: impl AsRef<Path>) -> io::Result<Self> {
        let start = directory(start.as_ref())?;
        for root in start.ancestors() {
            let repo = Self::at(root);
            if !exists_as(&repo.git_dir, Metadata::is_dir)? {
                continue;
            }
            if !exists_as(&repo.git_dir.join("objects"), Metadata::is_dir)?
                || !exists_as(&repo.git_dir.join("refs"), Metadata::is_dir)?
                || !exists_as(&repo.git_dir.join("HEAD"), Metadata::is_file)?
            {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    format!("incomplete repository: {}", repo.git_dir.display()),
                ));
            }
            repo.config_text()?;
            return Ok(repo);
        }
        Err(io::Error::new(
            ErrorKind::NotFound,
            format!("no .cogit repository found from {}; enter a repository or run 'cogit init' to start one", start.display()),
        ))
    }

    /// Read local settings only after checking the file type and repository format.
    pub fn config_text(&self) -> io::Result<String> {
        let path = self.git_dir.join("config");
        if !exists_as(&path, Metadata::is_file)? {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "missing .cogit/config; cannot determine repository format",
            ));
        }
        check_format(&path)
    }

    /// Initialize exactly this work tree. Existing files are never truncated.
    pub fn init(work_tree: impl AsRef<Path>) -> io::Result<(Self, InitStatus)> {
        let root = directory(work_tree.as_ref())?;
        if root.iter().any(|part| {
            let name = part.as_encoded_bytes();
            reserved_component(name)
        }) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "cannot initialize inside a .git or .cogit directory",
            ));
        }
        let repo = Self::at(&root);
        let mut dirs = Vec::new();
        let mut files = Vec::new();

        // Check parents before children, rejecting links and collisions before writing.
        let status = if exists_as(&repo.git_dir, Metadata::is_dir)? {
            InitStatus::Reinitialized
        } else {
            dirs.push(repo.git_dir.clone());
            InitStatus::Created
        };
        for name in DIRECTORIES {
            let path = repo.git_dir.join(name);
            if !exists_as(&path, Metadata::is_dir)? {
                dirs.push(path);
            }
        }
        for &(name, contents) in FILES {
            let path = repo.git_dir.join(name);
            if !exists_as(&path, Metadata::is_file)? {
                files.push((path, contents));
            } else if name == "config" {
                check_format(&path)?;
            }
        }
        for dir in dirs {
            fs::create_dir(dir)?;
        }
        for (path, contents) in files {
            File::create_new(path)?.write_all(contents.as_bytes())?;
        }
        Ok((repo, status))
    }
}

/// Only Git's original (implicit or explicit v0) SHA-1 layout is supported.
/// Reject extensions and config indirection rather than guessing their effect.
/// This check also runs before `init` repairs a single entry.
fn check_format(path: &Path) -> io::Result<String> {
    let unsupported = || {
        io::Error::new(ErrorKind::Unsupported,
        "unsupported repository format or config; expected Git format 0 (SHA-1) without extensions or includes")
    };
    let config = fs::read_to_string(path)?;
    for line in config.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if line.contains('\0') || line.ends_with('\\') {
            return Err(unsupported());
        }
        if let Some(section) = line.strip_prefix('[') {
            let (section, tail) = section.split_once(']').ok_or_else(unsupported)?;
            let tail = tail.trim_start();
            if !tail.is_empty() && !tail.starts_with(['#', ';']) {
                return Err(unsupported());
            }
            let name = section.trim().split(['.', ' ', '\t']).next().unwrap();
            if ["extensions", "include", "includeif"]
                .iter()
                .any(|s| name.eq_ignore_ascii_case(s))
            {
                return Err(unsupported());
            }
            continue;
        }
        let (key, value) = line.split_once('=').unwrap_or((line, ""));
        let key = key.trim();
        if !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return Err(unsupported());
        }
        if key.eq_ignore_ascii_case("repositoryformatversion") {
            let value = value.split(['#', ';']).next().unwrap().trim();
            if !matches!(value, "0" | "\"0\"") {
                return Err(unsupported());
            }
        }
    }
    Ok(config)
}

/// Some macOS filesystems ignore these Unicode characters when matching names.
/// Apply the same conservative metadata boundary to portable trees and indexes.
pub(crate) fn reserved_component(name: &[u8]) -> bool {
    let reserved = |s: &[u8]| {
        matches!(s, b"" | b"." | b"..")
            || s.eq_ignore_ascii_case(b".git")
            || s.eq_ignore_ascii_case(b".cogit")
    };
    if name.is_ascii() {
        return reserved(name);
    }
    let Ok(text) = std::str::from_utf8(name) else {
        return false;
    };
    let visible:String=text.chars().filter(|ch| !matches!(ch, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}')).collect();
    reserved(visible.as_bytes())
}

fn directory(path: &Path) -> io::Result<PathBuf> {
    let root = path.canonicalize()?;
    if !fs::metadata(&root)?.is_dir() {
        return Err(io::Error::new(
            ErrorKind::NotADirectory,
            format!("not a directory: {}", root.display()),
        ));
    }
    Ok(root)
}

/// Only absence is repairable. In particular, do not follow even dangling symlinks.
fn exists_as(path: &Path, expected: fn(&Metadata) -> bool) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if expected(&meta) => Ok(true),
        Ok(_) => Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("unexpected file type: {}", path.display()),
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
