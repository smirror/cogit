use std::fmt;
use std::str::FromStr;

pub const OBJECT_ID_LEN: usize = 20;
const OBJECT_ID_HEX_LEN: usize = OBJECT_ID_LEN * 2;

/// The raw 20-byte SHA-1 identifier used by this Git-compatible repository.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ObjectId([u8; OBJECT_ID_LEN]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParseObjectIdError {
    InvalidLength,
    InvalidHex,
}

impl fmt::Display for ParseObjectIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength => write!(
                f,
                "object ID must contain exactly 40 hexadecimal characters"
            ),
            Self::InvalidHex => write!(f, "object ID contains a non-hexadecimal character"),
        }
    }
}

impl std::error::Error for ParseObjectIdError {}

impl ObjectId {
    pub const fn from_bytes(bytes: [u8; OBJECT_ID_LEN]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; OBJECT_ID_LEN] {
        &self.0
    }
}

impl AsRef<[u8]> for ObjectId {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl FromStr for ObjectId {
    type Err = ParseObjectIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.len() != OBJECT_ID_HEX_LEN {
            return Err(ParseObjectIdError::InvalidLength);
        }
        let mut bytes = [0; OBJECT_ID_LEN];
        hex::decode_to_slice(value, &mut bytes).map_err(|_| ParseObjectIdError::InvalidHex)?;
        Ok(Self(bytes))
    }
}
