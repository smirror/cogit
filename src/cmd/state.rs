//! One checksummed record per interrupted operation. The caller serializes
//! writers with the workspace guard; no recovery data is stored in a ref.
use cogit::repository::Repository;
use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::io::{self, Write};

pub fn save(repo: &Repository, name: &str, plan: &impl Serialize, create: bool) -> io::Result<()> {
    let payload = serde_json::to_vec(plan)?;
    let mut file = tempfile::NamedTempFile::new_in(repo.git_dir())?;
    file.write_all(&payload)?;
    file.write_all(repo.hash_kind().digest(&payload).as_bytes())?;
    file.as_file().sync_all()?;
    let path = repo.git_dir().join(name);
    if create {
        file.persist_noclobber(path)?;
    } else {
        file.persist(path)?;
    }
    Ok(())
}

pub fn read<T: DeserializeOwned>(repo: &Repository, name: &str) -> io::Result<T> {
    let path = repo.git_dir().join(name);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(io::Error::other("not a regular operation record"));
    }
    let data = fs::read(path)?;
    let (body, sum) = data.split_at(data.len().saturating_sub(repo.hash_kind().len()));
    if repo.hash_kind().digest(body).as_bytes() != sum {
        return Err(io::Error::other(format!(
            "invalid checksum; preserve {name}"
        )));
    }
    Ok(serde_json::from_slice(body)?)
}
