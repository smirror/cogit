use super::id::{HashKind, ObjectId};
use super::invalid;
use std::collections::HashSet;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    File,
    Executable,
    Directory,
}

impl Mode {
    pub fn parse(raw: &[u8]) -> io::Result<Self> {
        match raw {
            b"100644" => Ok(Self::File),
            b"100755" => Ok(Self::Executable),
            b"40000" => Ok(Self::Directory),
            _ => Err(invalid(
                "unsupported tree mode (expected 100644, 100755 or 40000)",
            )),
        }
    }

    /// The mode of a regular file. Git records only the owner's execute bit.
    pub fn regular(executable: bool) -> Self {
        if executable {
            Self::Executable
        } else {
            Self::File
        }
    }

    pub fn raw(self) -> &'static str {
        match self {
            Self::File => "100644",
            Self::Executable => "100755",
            Self::Directory => "40000",
        }
    }

    pub fn kind(self) -> &'static str {
        if self == Self::Directory {
            "tree"
        } else {
            "blob"
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub mode: Mode,
    pub name: Vec<u8>,
    pub id: ObjectId,
}

impl Entry {
    // Git compares a directory as if its name ended with a slash.
    fn key(&self) -> impl Iterator<Item = u8> + '_ {
        self.name
            .iter()
            .copied()
            .chain((self.mode == Mode::Directory).then_some(b'/'))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tree(Vec<Entry>);

impl Tree {
    pub fn new(mut entries: Vec<Entry>) -> io::Result<Self> {
        entries.sort_unstable_by(|a, b| a.key().cmp(b.key()));
        Self::checked(entries)
    }

    fn checked(entries: Vec<Entry>) -> io::Result<Self> {
        let mut names = HashSet::new();
        for entry in &entries {
            let name = &entry.name;
            if name.contains(&0)
                || name.contains(&b'/')
                || crate::repository::reserved_component(name)
            {
                return Err(invalid("invalid or reserved tree entry name"));
            }
            if !names.insert(name) {
                return Err(invalid("duplicate tree entry name"));
            }
            if entry.id.is_zero() || entry.id.kind() != entries[0].id.kind() {
                return Err(invalid("null tree entry ID"));
            }
        }
        if entries
            .windows(2)
            .any(|pair| pair[0].key().gt(pair[1].key()))
        {
            return Err(invalid("tree entries are out of Git order"));
        }
        Ok(Self(entries))
    }

    pub fn entries(&self) -> &[Entry] {
        &self.0
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for entry in &self.0 {
            bytes.extend_from_slice(entry.mode.raw().as_bytes());
            bytes.push(b' ');
            bytes.extend_from_slice(&entry.name);
            bytes.push(0);
            bytes.extend_from_slice(entry.id.as_bytes());
        }
        bytes
    }

    pub fn decode(input: &[u8]) -> io::Result<Self> {
        Self::decode_for(input, HashKind::Sha1)
    }

    pub fn decode_for(mut input: &[u8], hash: HashKind) -> io::Result<Self> {
        let mut entries = Vec::new();
        while !input.is_empty() {
            let end = input
                .iter()
                .position(|&c| c == 0)
                .ok_or_else(|| invalid("missing tree NUL"))?;
            let mut parts = input[..end].splitn(2, |&c| c == b' ');
            let mode = Mode::parse(parts.next().unwrap())?;
            let name = parts
                .next()
                .ok_or_else(|| invalid("missing entry name"))?
                .to_vec();
            let (oid, rest) = input[end + 1..]
                .split_at_checked(hash.len())
                .ok_or_else(|| invalid("truncated tree entry ID"))?;
            entries.push(Entry {
                mode,
                name,
                id: hash.from_slice(oid)?,
            });
            input = rest;
        }
        Self::checked(entries)
    }

    pub fn listing(&self, nul: bool) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        for entry in &self.0 {
            write!(
                out,
                "{:0>6} {} {}\t",
                entry.mode.raw(),
                entry.mode.kind(),
                entry.id
            )?;
            if nul {
                out.extend_from_slice(&entry.name);
                out.push(0);
            } else {
                quote_name(&mut out, &entry.name)?;
                out.push(b'\n');
            }
        }
        Ok(out)
    }
}

// Default Git core.quotePath: C escapes and three-digit octal for non-ASCII bytes.
pub fn quote_name(out: &mut Vec<u8>, name: &[u8]) -> io::Result<()> {
    if name
        .iter()
        .all(|&c| matches!(c, b' '..=b'~') && !matches!(c, b'"' | b'\\'))
    {
        out.extend_from_slice(name);
        return Ok(());
    }
    out.push(b'"');
    for &c in name {
        match c {
            7..=13 => out.extend_from_slice(&[b'\\', b"abtnvfr"[(c - 7) as usize]]),
            b'"' | b'\\' => out.extend_from_slice(&[b'\\', c]),
            b' '..=b'~' => out.push(c),
            _ => write!(out, "\\{c:03o}")?,
        }
    }
    out.push(b'"');
    Ok(())
}
