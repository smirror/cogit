//! Stateless requests within a single local protocol-v2 upload-pack session.
use super::format;
use super::packet::{lines, read, send, Packet, FLUSH};
use super::peer::{Peer, Session};
use crate::index::invalid;
use crate::object::{HashKind, ObjectId};
use std::collections::BTreeMap;
use std::io::{self, Write};

pub(super) struct Upload {
    pub hash: HashKind,
    pub branches: BTreeMap<String, ObjectId>,
    pub default: Option<String>,
    pub head: Option<ObjectId>,
    pub session: Session,
}

fn command(session: &mut Session, name: &str, hash: HashKind) -> io::Result<()> {
    let out = session.writer();
    send(out, format!("command={name}\n").as_bytes())?;
    let value = match hash {
        HashKind::Sha1 => "sha1",
        HashKind::Sha256 => "sha256",
    };
    send(out, format!("object-format={value}\n").as_bytes())?;
    out.write_all(b"0001")
}

// `done` ends negotiation in a single round. No shallow, thin-pack, URI,
// sideband-all or other optional sections were requested.
fn packfile(input: &mut impl io::Read) -> io::Result<Vec<u8>> {
    match read(input)? {
        Packet::Data(header) if header == b"packfile\n" || header == b"packfile" => (),
        _ => return Err(invalid("expected packfile section")),
    }
    let mut data = Vec::new();
    let mut remaining = 256 * 1024 * 1024usize;
    loop {
        match read(input)? {
            Packet::Flush => return Ok(data),
            Packet::Data(bytes) => {
                remaining = remaining
                    .checked_sub(bytes.len() + 4)
                    .ok_or_else(|| invalid("excessive pack response"))?;
                match bytes.split_first() {
                    Some((1, block)) => data.extend_from_slice(block),
                    Some((2, _)) => (), // progress
                    Some((3, _)) => return Err(invalid("upload-pack reported an error")),
                    _ => return Err(invalid("bad pack sideband")),
                }
            }
            _ => return Err(invalid("unexpected pack delimiter")),
        }
    }
}

impl Upload {
    pub fn fetch(mut self, want: ObjectId, have: Option<ObjectId>) -> io::Result<Vec<u8>> {
        command(&mut self.session, "fetch", self.hash)?;
        let out = self.session.writer();
        send(out, b"no-progress\n")?;
        send(out, b"ofs-delta\n")?;
        send(out, format!("want {want}\n").as_bytes())?;
        if let Some(id) = have {
            send(out, format!("have {id}\n").as_bytes())?;
        }
        send(out, b"done\n")?;
        out.write_all(FLUSH)?;
        let data = packfile(&mut self.session.input)?;
        self.session.finish()?;
        Ok(data)
    }

    pub fn open(peer: &Peer) -> io::Result<Self> {
        let mut session = peer.connect("upload-pack")?;
        let caps = lines(&mut session.input)?;
        if caps.first().map(String::as_str) != Some("version 2")
            || !caps
                .iter()
                .any(|s| s == "ls-refs" || s.starts_with("ls-refs="))
            || !caps.iter().any(|s| s == "fetch" || s.starts_with("fetch="))
        {
            return Err(invalid("expected protocol v2 with ls-refs and fetch"));
        }
        let hash = format(caps.iter().map(String::as_str))?;
        command(&mut session, "ls-refs", hash)?;
        let out = session.writer();
        send(out, b"symrefs\n")?;
        if caps
            .iter()
            .filter_map(|c| c.strip_prefix("ls-refs="))
            .any(|c| c.split(' ').any(|k| k == "unborn"))
        {
            send(out, b"unborn\n")?;
        }
        send(out, b"ref-prefix HEAD\n")?;
        send(out, b"ref-prefix refs/heads/\n")?;
        out.write_all(FLUSH)?;
        let mut default = None;
        let mut head = None;
        let mut branches = BTreeMap::new();
        let bad = || invalid("inconsistent remote branch advertisement");
        for line in lines(&mut session.input)? {
            let mut fields = line.split(' ');
            let raw = fields.next().ok_or_else(bad)?;
            let name = fields.next().ok_or_else(bad)?;
            let id = if raw == "unborn" {
                None
            } else {
                let id = hash.parse(raw)?;
                if id.is_zero() {
                    return Err(bad());
                }
                Some(id)
            };
            if name == "HEAD" {
                if default.is_some() || head.is_some() {
                    return Err(bad());
                }
                head = id;
                if let Some(attr) = fields.next() {
                    let branch = attr
                        .strip_prefix("symref-target:refs/heads/")
                        .ok_or_else(bad)?;
                    crate::refs::validate(&format!("refs/heads/{branch}"))?;
                    default = Some(branch.to_owned());
                } else if head.is_none() {
                    return Err(bad());
                }
            } else if let Some(branch) = name.strip_prefix("refs/heads/") {
                crate::refs::validate(name)?;
                if branches
                    .insert(branch.to_owned(), id.ok_or_else(bad)?)
                    .is_some()
                {
                    return Err(bad());
                }
            } else {
                // ref-prefix is a hint, not a filter the server must enforce.
                continue;
            }
            if fields.next().is_some() {
                return Err(bad());
            }
        }
        if let Some(branch) = &default {
            if branches.get(branch).copied() != head {
                return Err(bad());
            }
        }
        Ok(Self {
            hash,
            branches,
            default,
            head,
            session,
        })
    }
}
