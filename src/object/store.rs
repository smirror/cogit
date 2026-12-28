use super::{digest, invalid as invalid_object, Object};
use crate::object::blob::Blob;
use crate::object::id::ObjectId;
use flate2::bufread::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum uncompressed payload of a single object.
pub const MAX_OBJECT_SIZE: u64 = 128 * 1024 * 1024;
pub const MAX_BLOB_SIZE: u64 = MAX_OBJECT_SIZE;
const MAX_HEADER_SIZE: usize = 128;
static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Git's fanout loose-object store, rooted at `.cogit/objects`.
#[derive(Clone, Debug)]
pub struct ObjectStore {
    root: PathBuf,
}

impl ObjectStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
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
        if object.size() as u64 > MAX_OBJECT_SIZE {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "object exceeds the supported size limit",
            ));
        }
        self.write_raw(&object.as_bytes())
    }

    fn write_raw(&self, raw: &[u8]) -> io::Result<ObjectId> {
        let object_id = digest(raw);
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

    /// Read, decompress, and verify a blob from its fanout path.
    pub fn read_blob(&self, object_id: &ObjectId) -> io::Result<Blob> {
        match self.read(object_id)? {
            Object::Blob(blob) => Ok(blob),
            _ => Err(invalid_object("expected a blob")),
        }
    }

    pub fn read(&self, object_id: &ObjectId) -> io::Result<Object> {
        match self.read_loose(object_id) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let pack = self.root.join("pack");
                match require_directory(&pack) {
                    Ok(()) => {
                        for entry in fs::read_dir(pack)? {
                            if entry?
                                .path()
                                .extension()
                                .is_some_and(|s| s == "pack" || s == "idx")
                            {
                                return Err(io::Error::new(
                                    ErrorKind::Unsupported,
                                    format!(
                                        "no loose object {object_id}; pack files are unsupported"
                                    ),
                                ));
                            }
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => (),
                    Err(e) => return Err(e),
                }
                Err(io::Error::new(
                    ErrorKind::NotFound,
                    format!("missing loose object {object_id}; check the full ID"),
                ))
            }
            result => result,
        }
    }

    fn read_loose(&self, object_id: &ObjectId) -> io::Result<Object> {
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

        if digest(&raw) != *object_id {
            return Err(invalid_object(
                "loose object does not match its requested ID",
            ));
        }
        Object::decode(raw)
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

fn require_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_dir() {
        return Err(invalid_object(format!(
            "object directory is not a real directory: {}",
            path.display()
        )));
    }
    Ok(())
}

fn path_exists(path: &Path) -> io::Result<bool> {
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
