use super::config::{Key, UserConfig};
use chrono::DateTime;
use cogit::object::commit::{Commit, Signature};
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use std::env;
use std::io::{self, Read};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn commit_tree(
    tree: ObjectId,
    parents: Vec<ObjectId>,
    messages: Vec<String>,
) -> io::Result<ObjectId> {
    create(&Repository::discover(".")?, tree, parents, messages)
}

pub fn create(
    repo: &Repository,
    tree: ObjectId,
    parents: Vec<ObjectId>,
    messages: Vec<String>,
) -> io::Result<ObjectId> {
    let store = repo.objects();
    if !matches!(store.read(&tree)?, Object::Tree(_)) {
        return Err(input("commit-tree requires a tree object"));
    }
    for parent in &parents {
        if !matches!(store.read(parent)?, Object::Commit(_)) {
            return Err(input("each -p must name a commit"));
        }
    }
    let now = timestamp()?;
    let config = UserConfig::read(repo)?;
    let author = identity("AUTHOR", now, &config)?;
    let committer = identity("COMMITTER", now, &config)?;
    let mut message = Vec::new();
    if messages.is_empty() {
        io::stdin().read_to_end(&mut message)?;
    } else {
        for text in messages {
            if !message.is_empty() {
                message.push(b'\n');
            }
            message.extend_from_slice(text.as_bytes());
            if !message.is_empty() && !message.ends_with(b"\n") {
                message.push(b'\n');
            }
        }
    }
    // Validate only on creation. Decoding existing objects must never recode bytes.
    validate_git_text(&message)?;
    let commit = Commit::new(tree, parents, author, committer, message)?;
    store.write(&Object::Commit(commit))
}

fn timestamp() -> io::Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .map_err(|_| input("invalid system time"))
}

pub(crate) fn committer(repo: &Repository) -> io::Result<Signature> {
    identity("COMMITTER", timestamp()?, &UserConfig::read(repo)?)
}

fn identity(role: &str, now: u64, config: &UserConfig) -> io::Result<Signature> {
    let required = |key: Key| {
        let field = key.field();
        let variable = format!("GIT_{role}_{}", field.to_ascii_uppercase());
        match env::var(&variable) {
            Ok(value) => Ok(value),
            Err(env::VarError::NotPresent) => config.identity_field(key)?.ok_or_else(|| input(format!(
                "run 'cogit config user.{field} <value>' or set {variable}; see 'cogit commit --help' for identity setup"
            ))),
            Err(env::VarError::NotUnicode(_)) => Err(input(format!("{variable} must be UTF-8"))),
        }
    };
    let name = required(Key::Name)?;
    let email = required(Key::Email)?;
    validate_git_text(name.as_bytes())?;
    validate_git_text(email.as_bytes())?;
    let date = match env::var(format!("GIT_{role}_DATE")) {
        Err(env::VarError::NotPresent) => format!("{now} +0000"),
        Err(_) => return Err(input("invalid Git date encoding")),
        Ok(value) => match DateTime::parse_from_rfc3339(&value) {
            // Chrono represents :60 as :59 plus at least one billion nanoseconds.
            // timestamp() alone would silently map it to the preceding second.
            Ok(date) if date.timestamp_subsec_nanos() >= 1_000_000_000 => {
                return Err(input(format!(
                    "GIT_{role}_DATE: unsupported leap second; use seconds 00–59"
                )));
            }
            Ok(date) => format!("{} {}", date.timestamp(), date.format("%z")),
            Err(_) => value.strip_prefix('@').unwrap_or(&value).to_owned(),
        },
    };
    // Git formats a newly supplied offset numerically. A stored -0000,
    // however, is part of the object ID and must survive Commit::decode.
    let date = match date.strip_suffix(" -0000") {
        Some(seconds) => format!("{seconds} +0000"),
        None => date,
    };
    Signature::new(ident_field(&name), ident_field(&email), &date)
}

// Trim Git's boundary punctuation from new identities only. Periods
// (e.g. "Alice Jr.") and punctuation inside a name are significant.
pub(super) fn ident_field(value: &str) -> &str {
    value.trim_matches([' ', '\t', '"', '\'', ',', ':', ';', '\\'])
}

/// One `-m` value as stored: validated, and ending in a newline.
pub(super) fn message_bytes(text: &str) -> io::Result<Vec<u8>> {
    validate_git_text(text.as_bytes())?;
    let mut bytes = text.as_bytes().to_vec();
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    Ok(bytes)
}

// Git can recode invalid UTF-8 and Unicode noncharacters in new commits.
// Reject these inputs rather than writing a different identity or message.
pub(super) fn validate_git_text(bytes: &[u8]) -> io::Result<()> {
    let text = std::str::from_utf8(bytes).map_err(|_| input("commit-tree requires UTF-8 text"))?;
    if text
        .chars()
        .any(|c| matches!(c, '\u{fdd0}'..='\u{fdef}') || (c as u32 & 0xffff) >= 0xfffe)
    {
        return Err(input(
            "commit-tree requires UTF-8 text without Unicode noncharacters",
        ));
    }
    Ok(())
}

fn input(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
