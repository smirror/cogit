use crate::object::HashKind;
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
const EXCLUDE: (&str, &str) = ("info/exclude", "# Local ignore patterns, one per line.\n");
const FILES: &[(&str, &str)] = &[
    ("config", CONFIG),
    EXCLUDE,
    ("HEAD", "ref: refs/heads/main\n"),
];

const TABLE_HEAD: &str = "ref: refs/heads/.invalid\n";
const TABLE_HEADS: &str = "this repository uses the reftable format\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum RefFormat {
    Files,
    Reftable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Format {
    hash: HashKind,
    refs: RefFormat,
}

impl Format {
    fn config(self) -> String {
        if self.hash == HashKind::Sha1 && self.refs == RefFormat::Files {
            return CONFIG.to_owned();
        }
        let mut text = CONFIG.replace("version = 0", "version = 1") + "[extensions]\n";
        if self.hash == HashKind::Sha256 {
            text.push_str("\tobjectFormat = sha256\n");
        }
        if self.refs == RefFormat::Reftable {
            text.push_str("\trefStorage = reftable\n");
        }
        text
    }
}

#[derive(Debug)]
pub struct Repository {
    format: Format,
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
            format: Format {
                hash: HashKind::Sha1,
                refs: RefFormat::Files,
            },
            work_tree: work_tree.to_owned(),
            git_dir: work_tree.join(".cogit"),
        }
    }

    pub(crate) fn isolated_object_config(&self) -> String {
        Format {
            hash: self.hash_kind(),
            refs: RefFormat::Files,
        }
        .config()
    }

    pub fn hash_kind(&self) -> HashKind {
        self.format.hash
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
            let mut repo = Self::at(root);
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
            repo.format = repo.read_config()?.1;
            repo.check_layout()?;
            return Ok(repo);
        }
        Err(io::Error::new(
            ErrorKind::NotFound,
            format!("no .cogit repository found from {}; enter a repository or run 'cogit init' to start one", start.display()),
        ))
    }

    /// Read local settings only after checking the file type and repository format.
    pub fn config_text(&self) -> io::Result<String> {
        let (text, format) = self.read_config()?;
        if self.format != format {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "repository format changed",
            ));
        }
        Ok(text)
    }

    fn read_config(&self) -> io::Result<(String, Format)> {
        let path = self.git_dir.join("config");
        if !exists_as(&path, Metadata::is_file)? {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "missing .cogit/config; cannot determine repository format",
            ));
        }
        check_format(&path)
    }

    // Check both the declaration and Git's deliberately unusable files-backend
    // sentinels. Never infer an empty files repository from a damaged stack.
    pub fn ref_format(&self) -> io::Result<RefFormat> {
        self.config_text()?;
        self.check_layout()
    }

    fn check_layout(&self) -> io::Result<RefFormat> {
        let format = self.format.refs;
        let table = exists_as(&self.git_dir.join("reftable"), Metadata::is_dir)?;
        let head = self.git_dir.join("HEAD");
        let heads = self.git_dir.join("refs/heads");
        let refs = exists_as(&self.git_dir.join("refs"), Metadata::is_dir)?;
        let sentinel = exists_as(&head, Metadata::is_file)?
            && fs::symlink_metadata(&head)?.len() == TABLE_HEAD.len() as u64
            && fs::read(head)? == TABLE_HEAD.as_bytes();
        if table != (format == RefFormat::Reftable) || table != sentinel {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "inconsistent reftable repository layout",
            ));
        }
        if table {
            if !refs
                || !exists_as(&heads, Metadata::is_file)?
                || fs::symlink_metadata(&heads)?.len() != TABLE_HEADS.len() as u64
                || fs::read(heads)? != TABLE_HEADS.as_bytes()
                || !exists_as(
                    &self.git_dir.join("reftable/tables.list"),
                    Metadata::is_file,
                )?
            {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "incomplete reftable repository layout",
                ));
            }
        } else if refs {
            // A missing directory is repairable, a reftable sentinel is not.
            exists_as(&heads, Metadata::is_dir)?;
        }
        Ok(format)
    }

    pub(crate) fn reftable(&self) -> io::Result<bool> {
        Ok(self.ref_format()? == RefFormat::Reftable)
    }

    /// Initialize exactly this work tree. Existing files are never truncated.
    pub fn init(work_tree: impl AsRef<Path>) -> io::Result<(Self, InitStatus)> {
        Self::init_with_format(work_tree, None)
    }

    pub fn init_with_format(
        work_tree: impl AsRef<Path>,
        requested: Option<RefFormat>,
    ) -> io::Result<(Self, InitStatus)> {
        Self::init_with_formats(work_tree, requested, None)
    }

    pub fn init_with_formats(
        work_tree: impl AsRef<Path>,
        requested: Option<RefFormat>,
        hash: Option<HashKind>,
    ) -> io::Result<(Self, InitStatus)> {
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
        let mut repo = Self::at(&root);
        repo.format = Format {
            hash: hash.unwrap_or_default(),
            refs: requested.unwrap_or(RefFormat::Files),
        };
        let mut dirs = Vec::new();
        let mut files = Vec::new();

        // Check parents before children, rejecting links and collisions before writing.
        let status = if exists_as(&repo.git_dir, Metadata::is_dir)? {
            InitStatus::Reinitialized
        } else {
            dirs.push(repo.git_dir.clone());
            InitStatus::Created
        };
        if status == InitStatus::Reinitialized {
            // An empty, interrupted files-layout skeleton has no format-bearing
            // data. Never guess the hash for a populated store missing config.
            if exists_as(&repo.git_dir.join("config"), Metadata::is_file)? {
                repo.format = repo.read_config()?.1;
            } else {
                check_empty_skeleton(&repo.git_dir)?;
                repo.format = Format {
                    hash: HashKind::Sha1,
                    refs: RefFormat::Files,
                };
            }
            let existing = repo.check_layout()?;
            if requested.is_some_and(|format| format != existing)
                || hash.is_some_and(|h| h != repo.format.hash)
            {
                return Err(io::Error::new(
                    ErrorKind::Unsupported,
                    "init cannot migrate reference storage or object format",
                ));
            }
            if existing == RefFormat::Reftable {
                let repo = Self::discover(root)?;
                repo.resolve_ref("HEAD")?;
                return Ok((repo, status));
            }
        } else if requested == Some(RefFormat::Reftable) {
            fs::create_dir(&repo.git_dir)?;
            for name in [
                "reftable",
                "objects",
                "objects/info",
                "objects/pack",
                "refs",
                "info",
            ] {
                fs::create_dir(repo.git_dir.join(name))?;
            }
            let config = repo.format.config();
            for (name, contents) in [
                ("config", config.as_str()),
                ("HEAD", TABLE_HEAD),
                ("refs/heads", TABLE_HEADS),
                EXCLUDE,
            ] {
                let mut file = File::create_new(repo.git_dir.join(name))?;
                file.write_all(contents.as_bytes())?;
                file.sync_all()?;
            }
            crate::refs::reftable::init(&repo)?;
            for dir in [repo.git_dir.join("refs"), repo.git_dir.clone(), root] {
                File::open(dir)?.sync_all()?;
            }
            return Ok((repo, status));
        }
        for name in DIRECTORIES {
            let path = repo.git_dir.join(name);
            if !exists_as(&path, Metadata::is_dir)? {
                dirs.push(path);
            }
        }
        let config = repo.format.config();
        for &(name, contents) in FILES {
            let contents = if name == "config" {
                config.as_str()
            } else {
                contents
            };
            let path = repo.git_dir.join(name);
            if !exists_as(&path, Metadata::is_file)? {
                files.push((path, contents));
            } else if name == "config" && check_format(&path)?.1 != repo.format {
                return Err(io::Error::new(
                    ErrorKind::Unsupported,
                    "ref format changed during init",
                ));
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

fn check_empty_skeleton(root: &Path) -> io::Result<()> {
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for item in fs::read_dir(dir)? {
            let item = item?;
            let path = item.path();
            if !item.file_type()?.is_dir()
                || !DIRECTORIES.iter().any(|name| path == root.join(name))
            {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "missing config in populated repository",
                ));
            }
            dirs.push(path);
        }
    }
    Ok(())
}

/// Reject unknown extensions and config indirection rather than guessing their effect.
/// This check also runs before `init` repairs a single entry.
fn check_format(path: &Path) -> io::Result<(String, Format)> {
    let unsupported = || {
        io::Error::new(ErrorKind::Unsupported,
        "unsupported repository format or config; expected Git format 0 (SHA-1) or format 1 with objectFormat=sha256 and/or refStorage=reftable")
    };
    let config = fs::read_to_string(path)?;
    let mut section_name = "";
    let mut version = None;
    let mut extensions = false;
    let mut table = false;
    let mut sha256 = false;
    for line in config.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        // Git writes literal backslashes in pairs; only an unpaired final
        // backslash continues the value onto the next line.
        let backslashes = line.len() - line.trim_end_matches('\\').len();
        if line.contains('\0') || !backslashes.is_multiple_of(2) {
            return Err(unsupported());
        }
        if let Some(section) = line.strip_prefix('[') {
            let (section, tail) = section.split_once(']').ok_or_else(unsupported)?;
            let tail = tail.trim_start();
            if !tail.is_empty() && !tail.starts_with(['#', ';']) {
                return Err(unsupported());
            }
            let name = section.trim().split(['.', ' ', '\t']).next().unwrap();
            section_name = section.trim();
            if name.eq_ignore_ascii_case("extensions") {
                if !section_name.eq_ignore_ascii_case("extensions") {
                    return Err(unsupported());
                }
                extensions = true;
            }
            if ["include", "includeif"]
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
        let value = value.split(['#', ';']).next().unwrap().trim();
        if section_name.eq_ignore_ascii_case("extensions") {
            let value = value
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(value);
            if !table
                && key.eq_ignore_ascii_case("refstorage")
                && value.eq_ignore_ascii_case("reftable")
            {
                table = true;
            } else if !sha256 && key.eq_ignore_ascii_case("objectformat") && value == "sha256" {
                sha256 = true;
            } else {
                return Err(unsupported());
            }
        } else if key.eq_ignore_ascii_case("repositoryformatversion") {
            if !section_name.eq_ignore_ascii_case("core") || version.is_some() {
                return Err(unsupported());
            }
            version = Some(match value {
                "0" | "\"0\"" => 0,
                "1" | "\"1\"" => 1,
                _ => return Err(unsupported()),
            });
        }
    }
    if !matches!(
        (version.unwrap_or(0), extensions, table || sha256),
        (0, false, false) | (1, true, true)
    ) {
        return Err(unsupported());
    }
    if version.is_none() {
        // Git defaults an omitted version to SHA-1. A truncated version-1
        // config looks identical: do not extend a foreign object namespace.
        let root = path
            .parent()
            .and_then(Path::parent)
            .ok_or_else(unsupported)?;
        let legacy = Repository::at(root);
        if exists_as(&legacy.git_dir.join("objects"), Metadata::is_dir)? {
            crate::pack::loose_ids(&legacy)?;
            crate::pack::packed_ids(&legacy)?;
        }
    }
    let format = Format {
        refs: if table {
            RefFormat::Reftable
        } else {
            RefFormat::Files
        },
        hash: if sha256 {
            HashKind::Sha256
        } else {
            HashKind::Sha1
        },
    };
    Ok((config, format))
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
