//! One explicit branch, one trusted local bare peer, no implicit integration.
mod clone;
mod graph;
mod packet;
mod peer;
mod push;
mod upload;

pub use clone::clone;
pub use push::push;

use crate::index::invalid;
use crate::object::{HashKind, ObjectId};
use crate::repository::Repository;
use peer::Peer;
use std::io::{self, Write};
use std::path::Path;
use upload::Upload;

fn format<'a>(caps: impl Iterator<Item = &'a str>) -> io::Result<HashKind> {
    let mut formats = caps.filter_map(|c| c.strip_prefix("object-format="));
    match (formats.next(), formats.next()) {
        (None | Some("sha1"), None) => Ok(HashKind::Sha1),
        (Some("sha256"), None) => Ok(HashKind::Sha256),
        _ => Err(invalid("unknown or ambiguous peer object format")),
    }
}

fn validate_branch(branch: &str) -> io::Result<()> {
    if branch == "HEAD"
        || branch.starts_with('-')
        || branch.starts_with("refs/")
        || branch.parse::<ObjectId>().is_ok()
    {
        return Err(invalid("use one short, unambiguous branch name"));
    }
    crate::refs::validate(&format!("refs/heads/{branch}"))?;
    crate::refs::validate(&format!("refs/remotes/origin/{branch}"))
}

fn receive(repo: &Repository, remote: Upload, branch: &str) -> io::Result<ObjectId> {
    validate_branch(branch)?;
    if remote.hash != repo.hash_kind() {
        return Err(invalid("peer and local object formats differ"));
    }
    let tip = *remote
        .branches
        .get(branch)
        .ok_or_else(|| invalid("unknown remote branch; check ls-remote"))?;
    let name = format!("refs/remotes/origin/{branch}");
    let _guard = crate::workspace::guard(repo, false)?;
    repo.check_ref_slot(&name)?;
    let before = repo.resolve_ref(&name)?;
    if before.target() != name || repo.resolve_ref("HEAD")?.target() == name {
        return Err(invalid("refusing a symbolic or checked-out tracking ref"));
    }
    for local in repo.ref_names("refs/heads")? {
        if repo.resolve_ref(&local)?.target() == name {
            return Err(invalid("a local branch points at the tracking ref"));
        }
    }
    let have = graph::local(repo, before.id)?;
    if before.id == Some(tip) {
        remote.session.finish()?;
    } else {
        let data = remote.fetch(tip, before.id)?;
        let batch = crate::pack::wire::decode(repo.hash_kind(), &data)?;
        drop(data);
        graph::install(repo, tip, before.id, &have, batch)?;
        repo.update_resolved(&before, tip)?;
    }
    Ok(tip)
}

/// Fetch never switches branches, integrates history or updates the index.
pub fn fetch(repo: &Repository, path: &Path, branch: &str) -> io::Result<Vec<u8>> {
    validate_branch(branch)?;
    let remote = Upload::open(&Peer::open(path)?)?;
    let id = receive(repo, remote, branch)?;
    Ok(
        format!("refs/remotes/origin/{branch} {id}\nHEAD and working files unchanged.\n")
            .into_bytes(),
    )
}

/// Like git ls-remote --symref, restricted to HEAD and local branches.
pub fn ls_remote(path: &Path) -> io::Result<Vec<u8>> {
    let remote = Upload::open(&Peer::open(path)?)?;
    remote.session.finish()?;
    let mut out = Vec::new();
    if let Some(name) = remote.default {
        let kind = if remote.head.is_some() {
            "ref:"
        } else {
            "unborn"
        };
        writeln!(out, "{kind} refs/heads/{name}\tHEAD")?;
    }
    if let Some(id) = remote.head {
        writeln!(out, "{id}\tHEAD")?;
    }
    for (name, id) in remote.branches {
        writeln!(out, "{id}\trefs/heads/{name}")?;
    }
    Ok(out)
}
