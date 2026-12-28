//! Local and per-user cogit identity. Never consult Git's global config.
use super::commit_tree::{ident_field, validate_git_text};
use clap::{Args, ValueEnum};
use cogit::repository::Repository;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::ops::Range;
use std::os::unix::fs::OpenOptionsExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Key {
    #[value(name = "user.name")]
    Name,
    #[value(name = "user.email")]
    Email,
}

impl Key {
    pub fn field(self) -> &'static str {
        match self {
            Key::Name => "name",
            Key::Email => "email",
        }
    }
}

#[derive(Args)]
pub struct ConfigArgs {
    /// Use $HOME/.cogitconfig instead of this repository's .cogit/config.
    #[arg(long)]
    global: bool,
    /// Print the setting (the default when VALUE is omitted).
    #[arg(long, conflicts_with_all = ["unset", "list", "value"])]
    get: bool,
    /// Remove the setting at this scope.
    #[arg(long, conflicts_with_all = ["list", "value"])]
    unset: bool,
    /// Show user.name and user.email at this scope only.
    #[arg(long, conflicts_with_all = ["key", "value"])]
    list: bool,
    #[arg(required_unless_present = "list", ignore_case = true)]
    key: Option<Key>,
    /// Set the value. Quote names containing spaces.
    value: Option<String>,
}

const KEYS: [Key; 2] = [Key::Name, Key::Email];

struct Entry {
    key: Key,
    value: String,
    line: Range<usize>,
    contents: Range<usize>,
}

#[derive(Default)]
pub struct UserConfig {
    entries: Vec<Entry>,
    // Byte immediately after the last plain [user] header, not a subsection.
    insert_at: Option<usize>,
}

fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

// Parse a single-line value, keeping quoted whitespace and comment characters.
// Return the original value length so edits leave trailing comments in place.
fn decode(raw: &str) -> io::Result<(String, usize)> {
    let mut chars = raw.char_indices();
    let mut value = String::new();
    let mut quoted = false;
    let mut length = raw.len();
    while let Some((pos, ch)) = chars.next() {
        match ch {
            '#' | ';' if !quoted => {
                length = pos;
                break;
            }
            '"' => quoted = !quoted,
            '\\' => {
                let escaped = match chars.next().map(|(_, c)| c) {
                    Some(c @ ('"' | '\\')) => c,
                    Some('n') => '\n',
                    Some('t') => '\t',
                    Some('b') => '\x08',
                    _ => return Err(invalid("invalid escape in local user setting")),
                };
                value.push(escaped);
            }
            _ => value.push(ch),
        }
    }
    if quoted {
        return Err(invalid("unterminated quote in local user setting"));
    }
    let trimmed = raw[..length].trim_end_matches([' ', '\t']).len();
    value.truncate(value.len() - (length - trimmed));
    Ok((value, trimmed))
}

impl UserConfig {
    // Repository discovery has already checked the format and rejected
    // includes and continuations. Retain byte offsets for lossless editing.
    fn parse(text: &str) -> io::Result<Self> {
        let mut config = Self::default();
        let input = text.trim_start_matches('\u{feff}');
        let mut offset = text.len() - input.len();
        let mut user = false;
        for raw in input.split_inclusive('\n') {
            let start = offset;
            offset += raw.len();
            let line = raw.trim_end_matches(['\r', '\n']);
            if let Some(header) = line.trim_start().strip_prefix('[') {
                user = header
                    .split_once(']')
                    .is_some_and(|(s, _)| s.trim().eq_ignore_ascii_case("user"));
                if user {
                    config.insert_at = Some(offset);
                }
                continue;
            }
            if !user {
                continue;
            }
            let (field, raw_value) = line.split_once('=').unwrap_or((line, ""));
            let Some(key) = KEYS
                .into_iter()
                .find(|key| field.trim().eq_ignore_ascii_case(key.field()))
            else {
                continue;
            };
            if !line.contains('=') {
                return Err(invalid("expected '=' in local user setting"));
            }
            let raw_value = raw_value.trim_start_matches([' ', '\t']);
            let pos = start + line.len() - raw_value.len();
            let (value, len) = decode(raw_value)?;
            config.entries.push(Entry {
                key,
                value,
                line: start..offset,
                contents: pos..pos + len,
            });
        }
        Ok(config)
    }

    pub fn read(repo: &Repository) -> io::Result<Self> {
        Self::parse(&repo.config_text()?)
    }

    pub fn identity_field(&self, key: Key) -> io::Result<Option<String>> {
        if let Some(value) = self.get(key) {
            return Ok(Some(value.to_owned()));
        }
        if std::env::var_os("HOME").is_none() {
            return Ok(None);
        }
        Ok(Self::parse(&global_text(&global_path()?)?)?
            .get(key)
            .map(str::to_owned))
    }

    pub fn get(&self, key: Key) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|e| e.key == key)
            .map(|e| e.value.as_str())
    }

    fn edit(&self, text: &mut String, key: Key, value: Option<&str>) -> io::Result<()> {
        let mut entries = self.entries.iter().filter(|e| e.key == key);
        let entry = entries.next();
        if entries.next().is_some() {
            return Err(invalid(format!(
                "multiple user.{} settings; resolve duplicates in the selected config first",
                key.field()
            )));
        }
        let Some(value) = value else {
            let entry = entry.ok_or_else(|| missing(key))?;
            text.replace_range(entry.line.clone(), "");
            return Ok(());
        };
        validate_git_text(value.as_bytes())?;
        if ident_field(value).trim().is_empty()
            || value.trim() != value
            || value.contains(['<', '>'])
            || value.chars().any(char::is_control)
            || (key == Key::Email && value.contains(char::is_whitespace))
        {
            return Err(invalid(format!(
                "invalid user.{} for a Git identity",
                key.field()
            )));
        }
        let quoted = format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""));
        if let Some(entry) = entry {
            text.replace_range(entry.contents.clone(), &quoted);
        } else {
            let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let pos = self.insert_at.unwrap_or(text.len());
            let mut addition = String::new();
            if pos > 0 && !text[..pos].ends_with('\n') {
                addition.push_str(end);
            }
            if self.insert_at.is_none() {
                addition.push_str("[user]");
                addition.push_str(end);
            }
            addition.push_str(&format!("\t{} = {quoted}{end}", key.field()));
            text.insert_str(pos, &addition);
        }
        Ok(())
    }
}

fn missing(key: Key) -> io::Error {
    invalid(format!(
        "user.{} is not set; run 'cogit config user.{} <value>'",
        key.field(),
        key.field()
    ))
}

fn global_path() -> io::Result<std::path::PathBuf> {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(".cogitconfig"))
        .ok_or_else(|| invalid("set HOME to an absolute directory before using --global"))
}

fn global_text(path: &std::path::Path) -> io::Result<String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Ok(meta) if meta.is_file() => (),
        Ok(_) => {
            return Err(invalid(
                "expected a regular $HOME/.cogitconfig, not a symlink or directory",
            ))
        }
        Err(e) => return Err(e),
    }
    fs::read_to_string(path)
}

fn update(repo: Option<&Repository>, key: Key, value: Option<&str>) -> io::Result<()> {
    let _guard = repo
        .map(|r| cogit::workspace::guard(r, false))
        .transpose()?;
    let path = match repo {
        Some(r) => r.git_dir().join("config"),
        None => global_path()?,
    };
    let lock = path.with_extension("lock");
    let read = || match repo {
        Some(r) => r.config_text(),
        None => global_text(&path),
    };
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&lock)
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot lock {}; check other writers: {e}", path.display()),
            )
        })?;
    let result = (|| {
        let before = read()?;
        let mut next = before.clone();
        UserConfig::parse(&before)?.edit(&mut next, key, value)?;
        file.write_all(next.as_bytes())?;
        if repo.is_some() {
            file.set_permissions(fs::symlink_metadata(&path)?.permissions())?;
        }
        file.sync_all()?;
        if read()? != before {
            return Err(invalid("config changed; retry"));
        }
        fs::rename(&lock, &path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&lock);
    }
    result
}

pub fn run(args: ConfigArgs) -> io::Result<Vec<u8>> {
    let repo = if args.global {
        None
    } else {
        Some(Repository::discover(".")?)
    };
    let mut out = Vec::new();
    let config = || match &repo {
        Some(r) => UserConfig::read(r),
        None => UserConfig::parse(&global_text(&global_path()?)?),
    };
    match args.key {
        None => {
            let config = config()?;
            for key in KEYS {
                if let Some(value) = config.get(key) {
                    writeln!(out, "user.{}={value}", key.field())?;
                }
            }
        }
        Some(key) if args.unset || args.value.is_some() => {
            update(repo.as_ref(), key, args.value.as_deref())?
        }
        Some(key) => {
            let config = config()?;
            writeln!(out, "{}", config.get(key).ok_or_else(|| missing(key))?)?;
        }
    }
    Ok(out)
}
