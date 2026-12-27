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
            return Ok(repo);
        }
        Err(io::Error::new(
            ErrorKind::NotFound,
            format!("no .cogit repository found from {}", start.display()),
        ))
    }

    /// Initialize exactly this work tree. Existing files are never truncated.
    pub fn init(work_tree: impl AsRef<Path>) -> io::Result<(Self, InitStatus)> {
        let root = directory(work_tree.as_ref())?;
        if root.iter().any(|part| {
            let name = part.as_encoded_bytes();
            name.eq_ignore_ascii_case(b".git") || name.eq_ignore_ascii_case(b".cogit")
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
