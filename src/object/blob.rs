use super::{digest, frame, ObjectId};

/// A Git blob stores uninterpreted bytes; its size is always measured in bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Blob {
    content: Vec<u8>,
}

impl Blob {
    pub fn new(content: Vec<u8>) -> Self {
        Self { content }
    }

    pub fn content(&self) -> &[u8] {
        &self.content
    }

    pub fn size(&self) -> usize {
        self.content.len()
    }

    pub fn as_bytes(&self) -> Vec<u8> {
        frame("blob", self.content())
    }

    pub fn object_id(&self) -> ObjectId {
        digest(&self.as_bytes())
    }
}
