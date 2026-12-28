//! Repository-local commit identity. Keep unrelated Git config text intact.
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
    /// Print the local setting (the default when VALUE is omitted).
    #[arg(long, conflicts_with_all = ["unset", "list", "value"])]
    get: bool,
    /// Remove the local setting.
    #[arg(long, conflicts_with_all = ["list", "value"])]
    unset: bool,
    /// Show the local user.name and user.email settings only.
    #[arg(long, conflicts_with_all = ["key", "value"])]
    list: bool,
    #[arg(required_unless_present = "list", ignore_case = true)]
    key: Option<Key>,
    /// Set the local value. Quote names containing spaces.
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
                "multiple user.{} settings; resolve duplicates in .cogit/config first",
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

fn update(repo: &Repository, key: Key, value: Option<&str>) -> io::Result<()> {
    let _guard = cogit::workspace::guard(repo, false)?;
    let path = repo.git_dir().join("config");
    let lock = repo.git_dir().join("config.lock");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&lock)
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot lock .cogit/config; check other writers: {e}"),
            )
        })?;
    let result = (|| {
        let before = repo.config_text()?;
        let mut next = before.clone();
        UserConfig::parse(&before)?.edit(&mut next, key, value)?;
        file.write_all(next.as_bytes())?;
        file.set_permissions(fs::symlink_metadata(&path)?.permissions())?;
        file.sync_all()?;
        if repo.config_text()? != before {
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
    let repo = Repository::discover(".")?;
    let mut out = Vec::new();
    match args.key {
        None => {
            let config = UserConfig::read(&repo)?;
            for key in KEYS {
                if let Some(value) = config.get(key) {
                    writeln!(out, "user.{}={value}", key.field())?;
                }
            }
        }
        Some(key) if args.unset || args.value.is_some() => {
            update(&repo, key, args.value.as_deref())?
        }
        Some(key) => {
            let config = UserConfig::read(&repo)?;
            writeln!(out, "{}", config.get(key).ok_or_else(|| missing(key))?)?;
        }
    }
    Ok(out)
}
