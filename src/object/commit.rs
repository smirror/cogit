use super::{invalid, ObjectId};
use chrono::DateTime;
use std::collections::HashSet;
use std::fmt::Write;
use std::io;

/// A validated Git identity line. Keep the offset spelling, including -0000.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Signature(String);

impl Signature {
    pub fn new(name: &str, email: &str, date: &str) -> io::Result<Self> {
        if [name, email].iter().any(|s| {
            s.is_empty()
                || s.trim() != *s
                || s.contains(['<', '>'])
                || s.chars().any(char::is_control)
        }) || email.contains(char::is_whitespace)
        {
            return Err(invalid("invalid name or email in Git identity"));
        }
        let (seconds, zone) = date
            .split_once(' ')
            .ok_or_else(|| invalid("expected <unix-seconds> <±HHMM>"))?;
        if !seconds.bytes().all(|b| b.is_ascii_digit())
            || (seconds.len() > 1 && seconds.starts_with('0'))
            || seconds
                .parse::<i64>()
                .ok()
                .and_then(|s| DateTime::from_timestamp(s, 0))
                .is_none()
        {
            return Err(invalid("invalid commit timestamp"));
        }
        let digits = zone
            .strip_prefix(['+', '-'])
            .ok_or_else(|| invalid("missing timezone sign"))?;
        if digits.len() != 4
            || !digits.bytes().all(|b| b.is_ascii_digit())
            || &digits[..2] > "23"
            || &digits[2..] > "59"
        {
            return Err(invalid("invalid timezone; expected ±HHMM"));
        }
        Ok(Self(format!("{name} <{email}> {date}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Seconds since the epoch. `new` already validated both trailing fields.
    pub fn seconds(&self) -> u64 {
        self.0.rsplit(' ').nth(1).unwrap().parse().unwrap()
    }

    fn decode(line: &str) -> io::Result<Self> {
        let (name, rest) = line
            .split_once(" <")
            .ok_or_else(|| invalid("missing identity name"))?;
        let (email, date) = rest
            .split_once("> ")
            .ok_or_else(|| invalid("missing email or date"))?;
        Self::new(name, email, date)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Commit {
    tree: ObjectId,
    parents: Vec<ObjectId>,
    author: Signature,
    committer: Signature,
    message: Vec<u8>,
}

impl Commit {
    pub fn new(
        tree: ObjectId,
        parents: Vec<ObjectId>,
        author: Signature,
        committer: Signature,
        message: Vec<u8>,
    ) -> io::Result<Self> {
        let mut seen = HashSet::new();
        if tree.is_zero()
            || parents
                .iter()
                .any(|id| id.kind() != tree.kind() || id.is_zero() || !seen.insert(id))
        {
            return Err(invalid("null object ID or duplicate commit parent"));
        }
        if message.contains(&0) {
            return Err(invalid("NUL in commit message"));
        }
        Ok(Self {
            tree,
            parents,
            author,
            committer,
            message,
        })
    }

    pub fn tree(&self) -> ObjectId {
        self.tree
    }
    pub fn parents(&self) -> &[ObjectId] {
        &self.parents
    }
    pub fn author(&self) -> &Signature {
        &self.author
    }
    pub fn committer(&self) -> &Signature {
        &self.committer
    }
    pub fn message(&self) -> &[u8] {
        &self.message
    }

    pub fn subject(&self) -> &[u8] {
        self.message.split(|&b| b == b'\n').next().unwrap()
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut header = format!("tree {}\n", self.tree);
        for id in &self.parents {
            writeln!(header, "parent {id}").unwrap();
        }
        write!(
            header,
            "author {}\ncommitter {}\n\n",
            self.author.as_str(),
            self.committer.as_str()
        )
        .unwrap();
        let mut bytes = header.into_bytes();
        bytes.extend_from_slice(&self.message);
        bytes
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let split = bytes
            .windows(2)
            .position(|w| w == b"\n\n")
            .ok_or_else(|| invalid("missing blank line before commit message"))?;
        let header = std::str::from_utf8(&bytes[..split])
            .map_err(|_| invalid("unsupported non-UTF8 commit header"))?;
        let mut lines = header.split('\n').peekable();
        let tree = parse_id(field(lines.next(), "tree ")?)?;
        let mut parents = Vec::new();
        while let Some(line) = lines.next_if(|line| line.starts_with("parent ")) {
            parents.push(parse_id(&line[7..])?);
        }
        let author = Signature::decode(field(lines.next(), "author ")?)?;
        let committer = Signature::decode(field(lines.next(), "committer ")?)?;
        if lines.next().is_some() {
            return Err(invalid("unsupported extra commit header"));
        }
        Self::new(
            tree,
            parents,
            author,
            committer,
            bytes[split + 2..].to_vec(),
        )
    }
}

fn field<'a>(line: Option<&'a str>, prefix: &str) -> io::Result<&'a str> {
    line.and_then(|s| s.strip_prefix(prefix))
        .ok_or_else(|| invalid(format!("unexpected commit header; expected {prefix}")))
}

fn parse_id(value: &str) -> io::Result<ObjectId> {
    if value.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(invalid("non-canonical uppercase ID in commit"));
    }
    value
        .parse()
        .map_err(|e: super::id::ParseObjectIdError| invalid(e.to_string()))
}
