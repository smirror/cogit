use crate::object::id::ObjectId;
use sha1::{Digest, Sha1};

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

    /// Return the uncompressed Git object representation used to calculate its ID.
    pub fn as_bytes(&self) -> Vec<u8> {
        let size = self.content.len().to_string();
        let mut bytes = Vec::with_capacity(5 + size.len() + self.content.len());
        bytes.extend_from_slice(b"blob ");
        bytes.extend_from_slice(size.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&self.content);
        bytes
    }

    pub fn object_id(&self) -> ObjectId {
        let digest = Sha1::digest(self.as_bytes());
        let mut bytes = [0; crate::object::id::OBJECT_ID_LEN];
        bytes.copy_from_slice(&digest);
        ObjectId::from_bytes(bytes)
    }
}
