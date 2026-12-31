use super::index::{self, Row};
use super::{crc, delta, invalid, split_raw, HashKind, ObjectId, MAX_PACK};
use flate2::{write::ZlibEncoder, Compression};
use std::io::{self, Write};

const MAX_CANDIDATE: usize = 8 * 1024 * 1024;

pub(super) struct Writer {
    hash: HashKind,
    data: Vec<u8>,
    rows: Vec<Row>,
    bases: [Option<delta::Base>; 4],
}

fn entry(kind: u8, body: &[u8], distance: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![(kind << 4) | (body.len() & 15) as u8];
    if body.len() >= 16 {
        bytes[0] |= 128;
        delta::put_size(&mut bytes, body.len() >> 4);
    }
    if distance != 0 {
        crate::offset::write(&mut bytes, distance);
    }
    let mut encoder = ZlibEncoder::new(bytes, Compression::default());
    encoder.write_all(body)?;
    encoder.finish()
}

impl Writer {
    pub fn new(count: usize, hash: HashKind) -> Self {
        let mut data = b"PACK\0\0\0\x02".to_vec();
        data.extend_from_slice(&(count as u32).to_be_bytes());
        Self {
            hash,
            data,
            rows: Vec::with_capacity(count),
            bases: Default::default(),
        }
    }

    pub fn add(&mut self, id: ObjectId, raw: &[u8]) -> io::Result<()> {
        let (kind, body) = split_raw(raw)?;
        let offset = self.data.len();
        let mut bytes = entry(kind, body, 0)?;
        // Keep one plain base of each type. Compare actual on-disk lengths,
        // including the distance, instead of assuming shorter code wins.
        if (16..=MAX_CANDIDATE).contains(&body.len()) {
            let base = &mut self.bases[kind as usize - 1];
            let mut use_delta = false;
            if let Some(previous) = base {
                if let Some(code) = previous.encode(body) {
                    let delta = entry(6, &code, offset - previous.offset)?;
                    if delta.len() < bytes.len() {
                        use_delta = true;
                        bytes = delta;
                    }
                }
            }
            if !use_delta {
                *base = Some(delta::Base::new(body, offset));
            }
        }
        if offset + bytes.len() + self.hash.len() > MAX_PACK {
            return Err(invalid("output pack exceeds size limit"));
        }
        self.rows.push(Row {
            id,
            offset,
            crc: crc(&bytes),
        });
        self.data.extend_from_slice(&bytes);
        Ok(())
    }

    fn append_checksum(&mut self) -> ObjectId {
        let id = self.hash.digest(&self.data);
        self.data.extend_from_slice(id.as_bytes());
        id
    }

    pub fn finish_pack(mut self) -> Vec<u8> {
        self.append_checksum();
        self.data
    }

    pub fn finish(mut self) -> (ObjectId, Vec<u8>, Vec<u8>) {
        let id = self.append_checksum();
        (id, self.data, index::encode(&mut self.rows, id))
    }
}
