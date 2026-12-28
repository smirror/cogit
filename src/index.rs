//! Git index v2. Stat fields are caches, never the source of truth here.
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
}

/// Keys are slash-separated repository-relative bytes in Git index order.
pub type Snapshot = BTreeMap<Vec<u8>, Tracked>;

pub(crate) fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg.into())
}

pub fn validate_path(path: &[u8]) -> io::Result<()> {
    for part in path.split(|&b| b == b'/') {
        if matches!(part, b"" | b"." | b"..")
            || part.contains(&0)
            || part.eq_ignore_ascii_case(b".git")
            || part.eq_ignore_ascii_case(b".cogit")
        {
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
    if bytes.len() < 32 || &bytes[..4] != b"DIRC" || number(&bytes[4..]) != 2 {
        return Err(invalid("expected a Git index v2 header"));
    }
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
        if flags & 0xf000 != 0 {
            return Err(invalid("unsupported index flags or unmerged stage"));
        }
        let len = rest[62..]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| invalid("unterminated index path"))?;
        let size = (63 + len).next_multiple_of(8);
        if len.min(0xfff) != usize::from(flags)
            || size > rest.len()
            || rest[62 + len..size].iter().any(|&b| b != 0)
        {
            return Err(invalid("bad index path length or padding"));
        }
        let path = &rest[62..62 + len];
        if entries
            .last_key_value()
            .is_some_and(|(prev, _)| prev.as_slice() >= path)
        {
            return Err(invalid("duplicate or unordered index path"));
        }
        entries.insert(path.to_vec(), Tracked { mode, id });
        rest = &rest[size..];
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
    let mut out = b"DIRC\0\0\0\x02".to_vec();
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
        out.extend((path.len().min(0xfff) as u16).to_be_bytes());
        out.extend(path);
        out.resize(start + (63 + path.len()).next_multiple_of(8), 0);
    }
    out.extend(Sha1::digest(&out));
    Ok(out)
}

pub fn read(repo: &Repository) -> io::Result<Snapshot> {
    let path = repo.git_dir().join("index");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Snapshot::new()),
        Ok(meta) if meta.is_file() => decode(&fs::read(path)?),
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
