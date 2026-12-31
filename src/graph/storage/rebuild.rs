//! Explicit repair never takes history from the damaged cache. Keep valid
//! immutable layers at their old names and preserve damaged bytes separately.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

pub(super) fn preserve(repo: &Repository, bytes: &[u8]) -> io::Result<()> {
    let name = format!(
        "commit-graph-damaged-{}",
        hex::encode(Sha256::digest(bytes))
    );
    let root = File::open(repo.git_dir())?;
    let mut temp = tempfile::NamedTempFile::new_in(repo.git_dir())?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(repo.git_dir().join(&name)) {
        Ok(_) => root.sync_all()?,
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.error),
    }
    if read(&root, &name, bytes.len())? != bytes {
        return Err(changed());
    }
    eprintln!("Preserved damaged commit-graph data in .cogit/{name}");
    Ok(())
}

pub(super) fn check_hash(hash: HashKind, bytes: &[u8]) -> io::Result<()> {
    if bytes.starts_with(b"CGPH")
        && matches!(bytes.get(5), Some(1 | 2))
        && bytes[5] != hash.version()
    {
        return Err(invalid("foreign commit-graph hash"));
    }
    Ok(())
}

#[derive(PartialEq)]
struct Inputs {
    manifest: Option<Vec<u8>>,
    layers: BTreeMap<ObjectId, Vec<u8>>,
}

impl Inputs {
    fn read(hash: HashKind, dir: &File) -> io::Result<Self> {
        let manifest = optional(read(dir, CHAIN, MAX_LAYERS * (hash.hex_len() + 1)))?;
        if let Some(text) = &manifest {
            let foreign_width = if hash == HashKind::Sha1 { 64 } else { 40 };
            if text
                .split(|&b| b == b'\n')
                .any(|line| line.len() == foreign_width && line.iter().all(u8::is_ascii_hexdigit))
            {
                return Err(invalid("foreign commit-graph chain"));
            }
        }
        let mut layers = BTreeMap::new();
        let mut remaining = format::LIMIT;
        for entry in fs::Dir::read_from(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_str().map_err(|_| changed())?;
            if matches!(name, "." | ".." | CHAIN | "commit-graph-chain.lock") {
                continue;
            }
            let text = name
                .strip_prefix("graph-")
                .and_then(|s| s.strip_suffix(".graph"))
                .ok_or_else(changed)?;
            let id = hash.parse(text)?;
            if layer(id) != name {
                return Err(changed());
            }
            let bytes = read(dir, name, remaining)?;
            check_hash(hash, &bytes)?;
            remaining -= bytes.len();
            layers.insert(id, bytes);
        }
        Ok(Self { manifest, layers })
    }

    // Check longest chains first. A broken base invalidates its dependents,
    // not other branches or valid prefixes left by earlier consolidation.
    fn intact(&self, repo: &Repository) -> io::Result<HashSet<ObjectId>> {
        let hash = repo.hash_kind();
        let mut chains = Vec::new();
        for (&id, bytes) in &self.layers {
            if let Ok(mut chain) = format::bases(hash, bytes) {
                chain.push(id);
                chains.push(chain);
            }
        }
        chains.sort_unstable_by_key(|c| std::cmp::Reverse(c.len()));
        let mut valid = HashSet::new();
        let mut remaining = format::LIMIT;
        for chain in chains {
            if valid.contains(chain.last().unwrap()) {
                continue;
            }
            let mut data = Loaded::default();
            for id in chain {
                let Some(bytes) = self.layers.get(&id) else {
                    break;
                };
                remaining = remaining
                    .checked_sub(bytes.len())
                    .ok_or_else(|| invalid("too many retired commit-graphs"))?;
                let start = data.positions.len();
                if !bytes.ends_with(id.as_bytes()) || data.add(hash, bytes).is_err() {
                    break;
                }
                if let Err(error) = data
                    .graph
                    .check_rows(repo, data.positions[start..].iter().copied())
                {
                    match error.kind() {
                        io::ErrorKind::InvalidData | io::ErrorKind::NotFound => break,
                        _ => return Err(error),
                    }
                }
                valid.insert(id);
            }
        }
        Ok(valid)
    }
}

pub(super) fn split(
    repo: &Repository,
    changed_paths: bool,
    info: &File,
    single: &Lock<'_>,
    dir: &File,
) -> io::Result<usize> {
    let hash = repo.hash_kind();
    let mut lock = Lock::new(dir, CHAIN)?;
    let before = Inputs::read(hash, dir)?;
    let graph = CommitGraph::default().build_layer(repo, changed_paths, true)?;
    let (id, bytes) = format::encode(hash, &graph, changed_paths, &[], &[])?;
    let text = format!("{id}\n");
    lock.stage(text.as_bytes())?;
    let valid = before.intact(repo)?;
    if let Some(old) = &before.manifest {
        if manifest(hash, old).is_err() {
            preserve(repo, old)?;
        }
    }
    for (key, old) in &before.layers {
        if !valid.contains(key) {
            preserve(repo, old)?;
        }
    }
    let check = || -> io::Result<()> {
        single.check()?;
        lock.check()?;
        if !same_file(info, DIRECTORY, dir)?
            || optional(read(info, SINGLE, format::LIMIT))?.is_some()
        {
            return Err(changed());
        }
        Ok(())
    };
    check()?;
    if Inputs::read(hash, dir)? != before {
        return Err(changed());
    }
    // A damaged file may occupy the exact content-addressed name we need.
    // Replace that one atomically, after its backup is durable.
    if let Some(old) = before.layers.get(&id).filter(|_| !valid.contains(&id)) {
        let name = layer(id);
        let mut replacement = Lock::new(dir, &name)?;
        replacement.stage(&bytes)?;
        check()?;
        if read(dir, &name, old.len())? != *old {
            return Err(changed());
        }
        replacement.commit(&name, &bytes)?;
    } else {
        store(dir, id, &bytes)?;
    }
    dir.sync_all()?;
    check()?;
    if read(dir, &layer(id), bytes.len())? != bytes
        || optional(read(dir, CHAIN, MAX_LAYERS * (hash.hex_len() + 1)))? != before.manifest
    {
        return Err(changed());
    }
    // Both publication locks are still held. Only invalid, backed-up layers
    // are retired; the new layer is already durable even on interruption.
    for (key, old) in &before.layers {
        if *key != id && !valid.contains(key) {
            check()?;
            let name = layer(*key);
            if read(dir, &name, old.len())? != *old {
                return Err(changed());
            }
            fs::unlinkat(dir, name, AtFlags::empty())?;
        }
    }
    check()?;
    if optional(read(dir, CHAIN, MAX_LAYERS * (hash.hex_len() + 1)))? != before.manifest {
        return Err(changed());
    }
    lock.commit(CHAIN, text.as_bytes())?;
    remember(repo, id);
    Ok(graph.rows.len())
}
