//! One compare-and-swap update over receive-pack's v0 protocol.
use super::packet::{lines, send, FLUSH};
use super::peer::Peer;
use crate::index::invalid;
use crate::object::{HashKind, ObjectId};
use crate::repository::Repository;
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::path::Path;

struct Advertisement {
    old: Option<ObjectId>,
    capabilities: String,
    ofs_delta: bool,
}

fn discover(refs: &[String], target: &str, hash: HashKind) -> io::Result<Advertisement> {
    let bad = || invalid("invalid or ambiguous receive-pack advertisement");
    let (first, rest) = refs.split_first().ok_or_else(bad)?;
    let (first, caps) = first.split_once('\0').ok_or_else(bad)?;
    if caps.chars().any(char::is_control) {
        return Err(bad());
    }
    let caps = caps.split_ascii_whitespace();
    if super::format(caps.clone())? != hash {
        return Err(invalid("cannot push between different object formats"));
    }
    if !caps.clone().any(|c| c == "report-status") {
        return Err(invalid("cannot confirm a push without report-status"));
    }
    let mut capabilities = String::from("report-status");
    if let Some(format) = caps.clone().find(|c| c.starts_with("object-format=")) {
        capabilities.push(' ');
        capabilities.push_str(format);
    }
    let ofs_delta = caps.clone().any(|c| c == "ofs-delta");
    if ofs_delta {
        capabilities.push_str(" ofs-delta");
    }
    let mut old = None;
    let mut seen = BTreeSet::new();
    for line in std::iter::once(first).chain(rest.iter().map(String::as_str)) {
        let (raw, name) = line.split_once(' ').ok_or_else(bad)?;
        let id = hash.parse(raw)?;
        if name == "capabilities^{}" && id.is_zero() && refs.len() == 1 {
            continue;
        }
        crate::refs::validate(name)?;
        if id.is_zero() || !seen.insert(name) {
            return Err(bad());
        }
        if name == target {
            old = Some(id);
        }
    }
    Ok(Advertisement {
        old,
        capabilities,
        ofs_delta,
    })
}

fn unknown(error: io::Error) -> io::Error {
    io::Error::other(format!(
        "push outcome unknown: {error}; check the branch with cogit ls-remote before trying again"
    ))
}

// Only a complete report for our one command can confirm success or rejection.
fn report(input: &mut impl Read, target: &str) -> io::Result<Option<String>> {
    let response = lines(input)?;
    let bad = || invalid("invalid receive-pack status report");
    let [unpack, status] = response.as_slice() else {
        return Err(bad());
    };
    if response
        .iter()
        .any(|line| line.chars().any(char::is_control))
    {
        return Err(bad());
    }
    let unpack = unpack
        .strip_prefix("unpack ")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(bad)?;
    if unpack == "ok" && status == &format!("ok {target}") {
        return Ok(None);
    }
    let reason = status
        .strip_prefix("ng ")
        .and_then(|s| s.strip_prefix(target))
        .and_then(|s| s.strip_prefix(' '))
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(bad)?;
    Ok(Some(if unpack == "ok" {
        format!("peer rejected {target}: {reason}; check the remote branch and its update rules")
    } else {
        format!("peer could not unpack the push: {unpack}; check the peer's object store")
    }))
}

/// Publish the current local branch at the explicit destination, without updating tracking refs.
pub fn push(repo: &Repository, path: &Path, branch: &str) -> io::Result<Vec<u8>> {
    super::validate_branch(branch)?;
    let _guard = crate::workspace::guard(repo, false)?;
    let target = format!("refs/heads/{branch}");
    let head = repo.resolve_ref("HEAD")?;
    let tip = head
        .local_tip()
        .map_err(|_| invalid("switch to a local branch with a save before pushing"))?;
    let peer = Peer::open(path)?;
    let mut session = peer.connect("receive-pack")?;
    let hash = repo.hash_kind();
    let remote = discover(&lines(&mut session.input)?, &target, hash)?;
    peer.require_direct(&target)?;
    let ids = super::graph::outgoing(repo, tip, remote.old)?;
    let unchanged = || {
        if repo.resolve_ref("HEAD")? != head {
            return Err(invalid(
                "local branch changed; review its saves before pushing again",
            ));
        }
        Ok(())
    };
    if remote.old == Some(tip) {
        unchanged()?;
        session.writer().write_all(FLUSH)?;
        session.finish()?;
        return Ok(format!("{branch} is already up to date.\n").into_bytes());
    }
    // The wire encoder may choose offset deltas between objects in this pack.
    if !remote.ofs_delta && ids.len() > 1 {
        return Err(invalid("this push requires a peer with ofs-delta support"));
    }
    let pack = crate::pack::wire::encode(repo, &ids)?;
    let old = remote.old.unwrap_or_else(|| hash.zero());
    let command = format!("{old} {tip} {target}\0 {}\n", remote.capabilities);
    unchanged()?;
    peer.require_direct(&target)?;
    let out = session.writer();
    send(out, command.as_bytes()).map_err(unknown)?;
    out.write_all(FLUSH).map_err(unknown)?;
    // A peer that stopped reading early may still explain an unpack failure.
    let sent = out.write_all(&pack);
    session.close_write();
    let rejection = report(&mut session.input, &target).map_err(unknown)?;
    let finished = session.finish();
    if let Some(reason) = rejection {
        return Err(invalid(reason));
    }
    sent.and(finished).map_err(unknown)?;
    Ok(format!("Pushed {branch} to {tip}.\n").into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    const TARGET: &str = "refs/heads/main";

    #[test]
    fn empty_sha256_and_ambiguous_discovery() {
        let hash = HashKind::Sha256;
        let caps = "report-status ofs-delta object-format=sha256";
        let empty = format!("{} capabilities^{{}}\0{caps}", hash.zero());
        let remote = discover(std::slice::from_ref(&empty), TARGET, hash).unwrap();
        assert_eq!(remote.old, None);
        assert!(remote.capabilities.contains("object-format=sha256"));
        let id = hash.digest(b"tip");
        let line = format!("{id} {TARGET}");
        let first = format!("{line}\0{caps}");
        for refs in [
            vec![],
            vec![line.clone()],
            vec![empty, line.clone()],
            vec![first.clone(), line.clone()],
            vec![first.clone(), format!("{id} refs/heads/other\0{caps}")],
            vec![format!("{first} object-format=sha256")],
            vec![format!("{line}\0object-format=sha256")],
            vec![format!("{} {TARGET}\0{caps}", hash.zero())],
        ] {
            assert!(discover(&refs, TARGET, hash).is_err());
        }
    }

    fn response(status: &[&str]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for line in status {
            send(&mut bytes, line.as_bytes()).unwrap();
        }
        bytes.extend_from_slice(FLUSH);
        bytes
    }

    #[test]
    fn requires_complete_matching_report() {
        let ok = "ok refs/heads/main";
        let bytes = response(&["unpack ok", ok]);
        assert!(report(&mut bytes.as_slice(), TARGET).unwrap().is_none());
        for end in 0..bytes.len() {
            assert!(report(&mut &bytes[..end], TARGET).is_err());
        }
        for rows in [
            vec!["unpack ok"],
            vec!["unpack ok", ok, ok],
            vec!["unpack ok", "ok refs/heads/other"],
            vec!["unpack ok", "ng refs/heads/main"],
            vec!["unpack failed", ok],
            vec!["unpack ok", "ng refs/heads/main2 rejected"],
        ] {
            assert!(report(&mut response(&rows).as_slice(), TARGET).is_err());
        }
    }

    #[test]
    fn reports_rejection_and_unpack_failure() {
        for (unpack, reason) in [
            ("unpack ok", "hook declined"),
            ("unpack bad pack", "bad pack"),
        ] {
            let bytes = response(&[unpack, "ng refs/heads/main hook declined"]);
            let rejection = report(&mut bytes.as_slice(), TARGET).unwrap().unwrap();
            assert!(rejection.contains(reason));
        }
    }
}
