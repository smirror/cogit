use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::{fmt, io, str::FromStr};

/// The fixed width of a legacy SHA-1 ID. On disk use `HashKind::len`.
pub const OBJECT_ID_LEN: usize = 20;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, clap::ValueEnum)]
pub enum HashKind {
    #[default]
    Sha1,
    Sha256,
}

impl HashKind {
    #[allow(clippy::len_without_is_empty)] // A format width, not a collection.
    pub const fn len(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
        }
    }

    pub const fn hex_len(self) -> usize {
        2 * self.len()
    }

    pub const fn version(self) -> u8 {
        match self {
            Self::Sha1 => 1,
            Self::Sha256 => 2,
        }
    }

    pub const fn zero(self) -> ObjectId {
        match self {
            Self::Sha1 => ObjectId::Sha1([0; 20]),
            Self::Sha256 => ObjectId::Sha256([0; 32]),
        }
    }

    pub fn digest(self, data: &[u8]) -> ObjectId {
        match self {
            Self::Sha1 => ObjectId::Sha1(Sha1::digest(data).into()),
            Self::Sha256 => ObjectId::Sha256(Sha256::digest(data).into()),
        }
    }

    /// Append the digest of `bytes`, the trailer used by Git and our records.
    pub fn seal(self, mut bytes: Vec<u8>) -> Vec<u8> {
        let id = self.digest(&bytes);
        bytes.extend_from_slice(id.as_bytes());
        bytes
    }

    /// The bytes before a correct trailer. Short input is just a mismatch.
    pub fn unseal(self, bytes: &[u8]) -> Option<&[u8]> {
        let (body, sum) = bytes.split_at(bytes.len().saturating_sub(self.len()));
        (self.digest(body).as_bytes() == sum).then_some(body)
    }

    pub fn from_slice(self, bytes: &[u8]) -> io::Result<ObjectId> {
        let bad = |_| super::invalid("object ID width does not match repository");
        Ok(match self {
            Self::Sha1 => ObjectId::Sha1(bytes.try_into().map_err(bad)?),
            Self::Sha256 => ObjectId::Sha256(bytes.try_into().map_err(bad)?),
        })
    }

    pub fn check(self, id: ObjectId) -> io::Result<ObjectId> {
        if id.kind() != self {
            return Err(super::invalid("object ID width does not match repository"));
        }
        Ok(id)
    }

    pub fn parse(self, text: &str) -> io::Result<ObjectId> {
        self.check(
            text.parse()
                .map_err(|e: ParseObjectIdError| super::invalid(e.to_string()))?,
        )
    }
}

/// An ID carries its algorithm even outside the repository that produced it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ObjectId {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
}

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
                "object ID must contain exactly 40 or 64 hexadecimal characters"
            ),
            Self::InvalidHex => write!(f, "object ID contains a non-hexadecimal character"),
        }
    }
}

impl std::error::Error for ParseObjectIdError {}

impl ObjectId {
    pub const fn from_bytes(bytes: [u8; OBJECT_ID_LEN]) -> Self {
        Self::Sha1(bytes)
    }

    pub const fn kind(self) -> HashKind {
        match self {
            Self::Sha1(_) => HashKind::Sha1,
            Self::Sha256(_) => HashKind::Sha256,
        }
    }

    pub fn is_zero(self) -> bool {
        self == self.kind().zero()
    }

    pub const fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Sha1(bytes) => bytes,
            Self::Sha256(bytes) => bytes,
        }
    }
}

/// Cumulative counts by first byte, shared by every sorted Git ID table.
pub(crate) fn fanout(ids: impl Iterator<Item = ObjectId>) -> [u32; 256] {
    let mut counts = [0; 256];
    for id in ids {
        counts[id.as_bytes()[0] as usize] += 1;
    }
    for i in 1..256 {
        counts[i] += counts[i - 1];
    }
    counts
}

impl AsRef<[u8]> for ObjectId {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.as_bytes()))
    }
}

impl FromStr for ObjectId {
    type Err = ParseObjectIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        fn decode<const N: usize>(text: &str) -> Result<[u8; N], ParseObjectIdError> {
            let mut bytes = [0; N];
            hex::decode_to_slice(text, &mut bytes).map_err(|_| ParseObjectIdError::InvalidHex)?;
            Ok(bytes)
        }
        match value.len() {
            40 => decode(value).map(Self::Sha1),
            64 => decode(value).map(Self::Sha256),
            _ => Err(ParseObjectIdError::InvalidLength),
        }
    }
}
