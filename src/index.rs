//! Git index v2, plus the v3 intent-to-add flag for newly tracked paths.
//! Stat fields are caches, never the source of truth here.
use crate::object::tree::{quote_name, Mode};
use crate::object::ObjectId;
use crate::repository::Repository;
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tracked {
    pub mode: Mode,
    pub id: ObjectId,
    /// This path is tracked but has no saved content yet (Git `add -N`).
    pub intent: bool,
}

const EXTENDED: u16 = 0x4000;
const INTENT_TO_ADD: u16 = 0x2000;

/// Keys are slash-separated repository-relative bytes in Git index order.
pub type Snapshot = BTreeMap<Vec<u8>, Tracked>;

pub(crate) fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg.into())
}

pub fn validate_path(path: &[u8]) -> io::Result<()> {
    for part in path.split(|&b| b == b'/') {
        if part.contains(&0) || crate::repository::reserved_component(part) {
            return Err(invalid(format!(
                "unsafe repository path: {:?}",
                String::from_utf8_lossy(path)
            )));
        }
    }
    Ok(())
}

pub fn validate(entries: &Snapshot) -> io::Result<()> {
    for (path, file) in entries {
        validate_path(path)?;
        if file.intent && file.id != crate::object::blob::Blob::new(Vec::new()).object_id() {
            return Err(invalid("intent-to-add requires the empty blob ID"));
        }
        if file.mode == Mode::Directory || file.id.as_bytes() == &[0; 20] {
            return Err(invalid("invalid index mode or null object ID"));
        }
        for (i, &b) in path.iter().enumerate() {
            if b == b'/' && entries.contains_key(&path[..i]) {
                return Err(invalid("file/directory conflict in index"));
            }
        }
    }
    Ok(())
}

fn number(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

pub fn decode(bytes: &[u8]) -> io::Result<Snapshot> {
    if bytes.len() < 32 || &bytes[..4] != b"DIRC" || !matches!(number(&bytes[4..]), 2 | 3) {
        return Err(invalid("expected a Git index v2 or v3 header"));
    }
    let version = number(&bytes[4..]);
    let (data, checksum) = bytes.split_at(bytes.len() - 20);
    if &Sha1::digest(data)[..] != checksum {
        return Err(invalid("index checksum mismatch"));
    }
    let mut entries = Snapshot::new();
    let mut rest = &data[12..];
    for _ in 0..number(&data[8..]) {
        if rest.len() < 64 {
            return Err(invalid("truncated index entry"));
        }
        let mode = match number(&rest[24..]) {
            0o100644 => Mode::File,
            0o100755 => Mode::Executable,
            _ => return Err(invalid("unsupported index mode")),
        };
        let id = ObjectId::from_bytes(rest[40..60].try_into().unwrap());
        let flags = u16::from_be_bytes([rest[60], rest[61]]);
        let intent = flags & EXTENDED != 0;
        if flags & 0xb000 != 0
            || (intent && (version != 3 || rest[62..64] != INTENT_TO_ADD.to_be_bytes()))
        {
            return Err(invalid("unsupported index flags or unmerged stage"));
        }
        let offset = if intent { 64 } else { 62 };
        let len = rest[offset..]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| invalid("unterminated index path"))?;
        let size = (offset + len + 1).next_multiple_of(8);
        if len.min(0xfff) != usize::from(flags & 0x0fff)
            || size > rest.len()
            || rest[offset + len..size].iter().any(|&b| b != 0)
        {
            return Err(invalid("bad index path length or padding"));
        }
        let path = &rest[offset..offset + len];
        if entries
            .last_key_value()
            .is_some_and(|(prev, _)| prev.as_slice() >= path)
        {
            return Err(invalid("duplicate or unordered index path"));
        }
        entries.insert(path.to_vec(), Tracked { mode, id, intent });
        rest = &rest[size..];
    }
    if version == 3 && !entries.values().any(|entry| entry.intent) {
        return Err(invalid("index v3 is only supported for intent-to-add"));
    }
    // Optional cached extensions (e.g. TREE) are discarded on the next write.
    while !rest.is_empty() {
        if rest.len() < 8 || !rest[0].is_ascii_uppercase() {
            return Err(invalid("unknown mandatory or truncated index extension"));
        }
        let len = number(&rest[4..]) as usize;
        rest = rest[8..]
            .get(len..)
            .ok_or_else(|| invalid("truncated index extension"))?;
    }
    validate(&entries)?;
    Ok(entries)
}

pub fn encode(entries: &Snapshot) -> io::Result<Vec<u8>> {
    validate(entries)?;
    let version: u32 = if entries.values().any(|entry| entry.intent) {
        3
    } else {
        2
    };
    let mut out = b"DIRC".to_vec();
    out.extend(version.to_be_bytes());
    let count = u32::try_from(entries.len()).map_err(|_| invalid("index too large"))?;
    out.extend(count.to_be_bytes());
    for (path, file) in entries {
        let start = out.len();
        out.extend([0; 24]);
        let mode: u32 = if file.mode == Mode::Executable {
            0o100755
        } else {
            0o100644
        };
        out.extend(mode.to_be_bytes());
        out.extend([0; 12]);
        out.extend(file.id.as_bytes());
        let flags = path.len().min(0xfff) as u16 | if file.intent { EXTENDED } else { 0 };
        out.extend(flags.to_be_bytes());
        if file.intent {
            out.extend(INTENT_TO_ADD.to_be_bytes());
        }
        out.extend(path);
        out.resize(start + (out.len() - start + 1).next_multiple_of(8), 0);
    }
    out.extend(Sha1::digest(&out));
    Ok(out)
}

pub fn read(repo: &Repository) -> io::Result<Snapshot> {
    Ok(read_optional(repo)?.unwrap_or_default())
}

/// An absent index is normal before tracking anything. With saved paths it
/// is not evidence of an intentional `forget` of every path. Never let a
/// one-path update turn that absence into a valid but incomplete index.
pub(crate) fn read_for_update(repo: &Repository) -> io::Result<Snapshot> {
    if let Some(entries) = read_optional(repo)? {
        return Ok(entries);
    }
    if !crate::snapshot::from_tip(repo, repo.resolve_ref("HEAD")?.id)?.is_empty() {
        return Err(invalid("missing index; restore .cogit/index from a verified backup before changing tracked state"));
    }
    Ok(Snapshot::new())
}

fn read_optional(repo: &Repository) -> io::Result<Option<Snapshot>> {
    let path = repo.git_dir().join("index");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() => decode(&fs::read(path)?).map(Some),
        Ok(_) => Err(invalid("index must be a regular file")),
        Err(e) => Err(e),
    }
}

pub fn listing(entries: &Snapshot, stage: bool, nul: bool) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    for (path, file) in entries {
        if stage {
            write!(out, "{} {} 0\t", file.mode.raw(), file.id)?;
        }
        if nul {
            out.extend(path);
            out.push(0);
        } else {
            quote_name(&mut out, path)?;
            out.push(b'\n');
        }
    }
    Ok(out)
}

/// Acquire before reading; on any error leave the old index untouched.
pub struct IndexLock<'a> {
    repo: &'a Repository,
    path: PathBuf,
    file: File,
    published: bool,
}

impl<'a> IndexLock<'a> {
    pub fn acquire(repo: &'a Repository) -> io::Result<Self> {
        let path = repo.git_dir().join("index.lock");
        let file = File::create_new(&path).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot lock index; check other writers: {e}"),
            )
        })?;
        Ok(Self {
            repo,
            path,
            file,
            published: false,
        })
    }

    pub fn publish(mut self, expected: &Snapshot, entries: &Snapshot) -> io::Result<()> {
        self.file.write_all(&encode(entries)?)?;
        self.file.sync_all()?;
        if read(self.repo)? != *expected {
            return Err(invalid("index changed; retry"));
        }
        fs::rename(&self.path, self.repo.git_dir().join("index"))?;
        self.published = true;
        Ok(())
    }
}

impl Drop for IndexLock<'_> {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(&self.path);
        }
    }
}
