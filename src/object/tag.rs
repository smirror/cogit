//! An annotated tag is a Git object, not the ref that happens to name it.
use super::{commit::Signature, invalid, ObjectId};
use std::io;

#[derive(Debug, Eq, PartialEq)]
pub struct Tag {
    target: ObjectId,
    kind: &'static str,
    name: String,
    tagger: Signature,
    message: Vec<u8>,
}

impl Tag {
    pub fn new(
        target: ObjectId,
        kind: &str,
        name: &str,
        tagger: Signature,
        message: Vec<u8>,
    ) -> io::Result<Self> {
        let kind = match kind {
            "commit" => "commit",
            "tree" => "tree",
            "blob" => "blob",
            "tag" => "tag",
            _ => return Err(invalid("unknown tag target type")),
        };
        crate::refs::validate(&format!("refs/tags/{name}"))?;
        if target.as_bytes() == &[0; 20] || message.contains(&0) {
            return Err(invalid("null tag target or NUL in tag message"));
        }
        Ok(Self {
            target,
            kind,
            name: name.into(),
            tagger,
            message,
        })
    }

    pub fn target(&self) -> ObjectId {
        self.target
    }
    pub fn target_kind(&self) -> &'static str {
        self.kind
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut data = format!(
            "object {}\ntype {}\ntag {}\ntagger {}\n\n",
            self.target,
            self.kind,
            self.name,
            self.tagger.as_str()
        )
        .into_bytes();
        data.extend_from_slice(&self.message);
        data
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let bad = || invalid("invalid annotated tag header");
        let end = bytes
            .windows(2)
            .position(|p| p == b"\n\n")
            .ok_or_else(bad)?;
        let mut lines = std::str::from_utf8(&bytes[..end])
            .map_err(|_| bad())?
            .split('\n');
        let mut field = |prefix: &str| {
            lines
                .next()
                .and_then(|s| s.strip_prefix(prefix))
                .ok_or_else(bad)
        };
        let raw = field("object ")?;
        let target: ObjectId = raw.parse().map_err(|_| bad())?;
        let kind = field("type ")?;
        let name = field("tag ")?;
        let tagger = parse_signature(field("tagger ")?)?;
        if lines.next().is_some() || target.to_string() != raw {
            return Err(bad());
        }
        Self::new(target, kind, name, tagger, bytes[end + 2..].to_vec())
    }
}

pub(crate) fn parse_signature(line: &str) -> io::Result<Signature> {
    let bad = || invalid("invalid Git identity");
    let (name, rest) = line.split_once(" <").ok_or_else(bad)?;
    let (email, date) = rest.split_once("> ").ok_or_else(bad)?;
    Signature::new(name, email, date)
}
