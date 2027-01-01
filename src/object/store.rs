use super::{invalid as invalid_object, HashKind, Object};
use crate::object::blob::Blob;
use crate::object::id::ObjectId;
use flate2::bufread::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Maximum uncompressed payload of a single object.
pub const MAX_OBJECT_SIZE: u64 = 128 * 1024 * 1024;
pub const MAX_BLOB_SIZE: u64 = MAX_OBJECT_SIZE;
const MAX_HEADER_SIZE: usize = 128;
static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Git's loose and packed object store, rooted at `.cogit/objects`.
#[derive(Clone, Debug)]
pub struct ObjectStore {
    root: PathBuf,
    hash: HashKind,
    packs: crate::pack::Cache,
}

impl ObjectStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_hash(root, HashKind::Sha1)
    }

    pub fn with_hash(root: impl Into<PathBuf>, hash: HashKind) -> Self {
        Self {
            root: root.into(),
            hash,
            packs: Default::default(),
        }
    }

    /// Reuse packs already verified by another store of the same repository.
    pub(crate) fn sharing(mut self, packs: &crate::pack::Cache) -> Self {
        self.packs = packs.clone();
        self
    }

    /// Compress and atomically publish a blob without replacing an existing object.
    pub fn write_blob(&self, blob: &Blob) -> io::Result<ObjectId> {
        if blob.size() as u64 > MAX_BLOB_SIZE {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "blob exceeds the supported size limit",
            ));
        }
        self.write_raw(&blob.as_bytes())
    }

    pub fn write(&self, object: &Object) -> io::Result<ObjectId> {
        object.check_format(self.hash)?;
        if object.size() as u64 > MAX_OBJECT_SIZE {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "object exceeds the supported size limit",
            ));
        }
        self.write_raw(&object.as_bytes())
    }

    fn write_raw(&self, raw: &[u8]) -> io::Result<ObjectId> {
        let object_id = self.hash.digest(raw);
        let path = self.path_for(&object_id);
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "object path has no parent"))?;
        ensure_directory(&self.root)?;
        ensure_directory(parent)?;

        if path_exists(&path)? {
            self.check_existing(&object_id, raw)?;
            return Ok(object_id);
        }

        let (temp_path, file) = create_temporary_file(parent)?;
        let temp = TemporaryObjectFile(temp_path);
        let mut encoder = ZlibEncoder::new(file, Compression::default());
        encoder.write_all(raw)?;
        let file = encoder.finish()?;
        file.sync_all()?;
        drop(file);

        match fs::hard_link(&temp.0, &path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                self.check_existing(&object_id, raw)?;
            }
            Err(error) => return Err(error),
        }
        Ok(object_id)
    }

    /// Read, decompress, and verify a blob.
    pub fn read_blob(&self, object_id: &ObjectId) -> io::Result<Blob> {
        match self.read(object_id)? {
            Object::Blob(blob) => Ok(blob),
            _ => Err(invalid_object("expected a blob")),
        }
    }

    pub fn read(&self, object_id: &ObjectId) -> io::Result<Object> {
        Object::decode(self.read_raw(object_id)?, self.hash)
    }

    /// Verified canonical `<type> <size>\0<body>` bytes, without parsing or
    /// re-encoding the payload. A corrupt loose copy always wins over fallback.
    pub fn read_raw(&self, object_id: &ObjectId) -> io::Result<Vec<u8>> {
        match self.read_loose_raw(object_id) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                crate::pack::read(&self.root, object_id, &self.packs)
            }
            result => result,
        }
    }

    pub(crate) fn read_loose_raw(&self, object_id: &ObjectId) -> io::Result<Vec<u8>> {
        self.hash.check(*object_id)?;
        let path = self.path_for(object_id);
        require_directory(&self.root)?;
        require_directory(
            path.parent()
                .ok_or_else(|| invalid_object("object path has no parent"))?,
        )?;
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.file_type().is_file() {
            return Err(invalid_object(format!(
                "object path is not a regular file: {}",
                path.display()
            )));
        }

        let file = File::open(&path)?;
        let compressed_size = file.metadata()?.len();
        let decoder = ZlibDecoder::new(BufReader::new(file));
        let max_uncompressed = MAX_OBJECT_SIZE + MAX_HEADER_SIZE as u64;
        let mut raw = Vec::new();
        let mut limited = decoder.take(max_uncompressed + 1);
        // Draining forces flate2 to observe StreamEnd; a truncated zlib trailer is an error.
        limited.read_to_end(&mut raw)?;
        let decoder = limited.into_inner();
        if raw.len() as u64 > max_uncompressed {
            return Err(invalid_object("object exceeds the supported size limit"));
        }
        if decoder.total_in() != compressed_size {
            return Err(invalid_object("object has trailing compressed data"));
        }

        if self.hash.digest(&raw) != *object_id {
            return Err(invalid_object(
                "loose object does not match its requested ID",
            ));
        }
        crate::pack::split_raw(&raw)?;
        Ok(raw)
    }

    fn path_for(&self, object_id: &ObjectId) -> PathBuf {
        let hex = object_id.to_string();
        self.root.join(&hex[..2]).join(&hex[2..])
    }

    fn check_existing(&self, object_id: &ObjectId, expected: &[u8]) -> io::Result<()> {
        if self.read(object_id)?.as_bytes() != expected {
            return Err(invalid_object(
                "existing object differs from requested contents",
            ));
        }
        Ok(())
    }
}

fn ensure_directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(()),
        Ok(_) => Err(invalid_object(format!(
            "object directory is not a real directory: {}",
            path.display()
        ))),
        Err(error) if error.kind() == ErrorKind::NotFound => match fs::create_dir(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => require_directory(path),
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }
}

pub(crate) fn require_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_dir() {
        return Err(invalid_object(format!(
            "object directory is not a real directory: {}",
            path.display()
        )));
    }
    Ok(())
}

/// Identifies one version of a file that writers replace by rename, so that a
/// decoded copy can be reused until the next lookup observes another version.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    changed: (i64, i64),
}

impl Stamp {
    pub(crate) fn of(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    /// Filesystem clocks advance in ticks. A same-size rewrite of a file that
    /// changed just now could keep this stamp, so never reuse such a version.
    pub(crate) fn settled(&self) -> bool {
        const TICK: Duration = Duration::from_millis(100);
        let (Ok(secs), Ok(nanos)) = (self.changed.0.try_into(), self.changed.1.try_into()) else {
            return false;
        };
        SystemTime::now()
            .duration_since(UNIX_EPOCH + Duration::new(secs, nanos))
            .is_ok_and(|age| age >= TICK)
    }
}

/// Like `Path::try_exists`, but a dangling symlink is present.
pub(crate) fn path_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn create_temporary_file(parent: &Path) -> io::Result<(PathBuf, File)> {
    for _ in 0..16 {
        let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".cogit-{}-{sequence}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "could not allocate a unique temporary object file",
    ))
}

struct TemporaryObjectFile(PathBuf);

impl Drop for TemporaryObjectFile {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}
