//! Recovery-critical files directly under the metadata directory. Callers
//! serialize writers with the workspace guard; readers own their diagnostics.
use crate::repository::Repository;
use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::io::{self, Write};

/// Sync the complete bytes before the name becomes visible.
pub(crate) fn publish(
    repo: &Repository,
    name: &str,
    bytes: &[u8],
    replace: bool,
) -> io::Result<()> {
    let path = repo.git_dir().join(name);
    let mut temp = tempfile::NamedTempFile::new_in(repo.git_dir())?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    }
    .map_err(|e| e.error)?;
    Ok(())
}

/// Publish JSON followed by its digest in the repository's object format.
pub fn save(
    repo: &Repository,
    name: &str,
    value: &impl Serialize,
    replace: bool,
) -> io::Result<()> {
    let bytes = repo.hash_kind().seal(serde_json::to_vec(value)?);
    publish(repo, name, &bytes, replace)
}

pub fn read<T: DeserializeOwned>(repo: &Repository, name: &str) -> io::Result<T> {
    let path = repo.git_dir().join(name);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(io::Error::other("not a regular operation record"));
    }
    let data = fs::read(path)?;
    let body = repo
        .hash_kind()
        .unseal(&data)
        .ok_or_else(|| io::Error::other(format!("invalid checksum; preserve {name}")))?;
    Ok(serde_json::from_slice(body)?)
}
