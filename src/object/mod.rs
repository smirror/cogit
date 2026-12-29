pub mod blob;
pub mod commit;
pub mod id;
pub mod store;
pub mod tag;
pub mod tree;

use blob::Blob;
use commit::Commit;
pub use id::ObjectId;
use sha1::{Digest, Sha1};
use std::io;
use tag::Tag;
use tree::Tree;

#[derive(Debug, Eq, PartialEq)]
pub enum Object {
    Blob(Blob),
    Tree(Tree),
    Commit(Commit),
    Tag(Tag),
}

impl Object {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Blob(_) => "blob",
            Self::Tree(_) => "tree",
            Self::Commit(_) => "commit",
            Self::Tag(_) => "tag",
        }
    }

    pub fn size(&self) -> usize {
        match self {
            Self::Blob(blob) => blob.size(),
            Self::Tree(tree) => tree.encode().len(),
            Self::Commit(commit) => commit.encode().len(),
            Self::Tag(tag) => tag.encode().len(),
        }
    }

    pub fn as_bytes(&self) -> Vec<u8> {
        match self {
            Self::Blob(blob) => blob.as_bytes(),
            Self::Tree(tree) => frame(self.kind(), &tree.encode()),
            Self::Commit(commit) => frame(self.kind(), &commit.encode()),
            Self::Tag(tag) => frame(self.kind(), &tag.encode()),
        }
    }

    pub fn object_id(&self) -> ObjectId {
        digest(&self.as_bytes())
    }

    fn decode(mut raw: Vec<u8>) -> io::Result<Self> {
        let end = raw
            .iter()
            .position(|&c| c == 0)
            .ok_or_else(|| invalid("missing object header NUL"))?;
        let mut parts = raw[..end].splitn(2, |&c| c == b' ');
        let kind = parts.next().unwrap();
        let size = raw.len() - end - 1;
        if parts.next() != Some(size.to_string().as_bytes()) || size as u64 > store::MAX_OBJECT_SIZE
        {
            return Err(invalid("invalid object size or non-canonical header"));
        }
        match kind {
            b"blob" => Ok(Self::Blob(Blob::new(raw.split_off(end + 1)))),
            b"tree" => Tree::decode(&raw[end + 1..]).map(Self::Tree),
            b"commit" => Commit::decode(&raw[end + 1..]).map(Self::Commit),
            b"tag" => Tag::decode(&raw[end + 1..]).map(Self::Tag),
            _ => Err(invalid("unsupported Git object type")),
        }
    }
}

fn frame(kind: &str, content: &[u8]) -> Vec<u8> {
    let mut raw = format!("{kind} {}\0", content.len()).into_bytes();
    raw.extend_from_slice(content);
    raw
}

fn digest(raw: &[u8]) -> ObjectId {
    ObjectId::from_bytes(Sha1::digest(raw).into())
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
