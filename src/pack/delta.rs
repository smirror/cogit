//! Git's delta bytecode operates on unframed object bodies, not zlib bytes.
use super::{byte, invalid, MAX_SIZE};
use std::io;

// Size fields use low groups first (unlike OFS_DELTA distances).
pub(super) fn size(input: &mut &[u8], mut value: usize, mut shift: u32) -> io::Result<usize> {
    loop {
        let b = byte(input)?;
        if shift >= 28 || (shift > 0 && b == 0) {
            return Err(invalid("invalid pack size varint"));
        }
        value |= ((b & 127) as usize) << shift;
        if value > MAX_SIZE {
            return Err(invalid("packed object exceeds size limit"));
        }
        if b < 128 {
            return Ok(value);
        }
        shift += 7;
    }
}

pub(super) fn apply(base: &[u8], mut code: &[u8], budget: &mut usize) -> io::Result<Vec<u8>> {
    if size(&mut code, 0, 0)? != base.len() {
        return Err(invalid("incorrect delta base size"));
    }
    let target = size(&mut code, 0, 0)?;
    super::charge(budget, target)?;
    let mut result = Vec::new();
    while !code.is_empty() {
        let op = byte(&mut code)?;
        let chunk = if op & 128 != 0 {
            // Four optional offset bytes and three optional length bytes, little endian.
            let mut fields = [0; 8];
            for (i, field) in fields[..7].iter_mut().enumerate() {
                if op & (1 << i) != 0 {
                    *field = byte(&mut code)?;
                }
            }
            let start = u32::from_le_bytes(fields[..4].try_into().unwrap()) as usize;
            let len = u32::from_le_bytes(fields[4..].try_into().unwrap()) as usize;
            let len = if len == 0 { 65536 } else { len };
            base.get(start..)
                .and_then(|b| b.get(..len))
                .ok_or_else(|| invalid("delta copy outside base"))?
        } else if op != 0 {
            code.split_off(..op as usize)
                .ok_or_else(|| invalid("truncated delta insert"))?
        } else {
            return Err(invalid("reserved delta opcode"));
        };
        if chunk.len() > target - result.len() {
            return Err(invalid("delta exceeds result size"));
        }
        result.extend_from_slice(chunk);
    }
    if result.len() != target {
        return Err(invalid("incorrect delta result size"));
    }
    Ok(result)
}

pub(super) fn put_size(out: &mut Vec<u8>, mut value: usize) {
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

fn insert(out: &mut Vec<u8>, bytes: &[u8]) {
    for chunk in bytes.chunks(127) {
        out.push(chunk.len() as u8);
        out.extend_from_slice(chunk);
    }
}

fn copy(out: &mut Vec<u8>, start: usize, len: usize) {
    let op = out.len();
    out.push(128);
    // The writer limits candidate objects to less than 2^24 bytes.
    let fields = (start as u64 | (len as u64) << 32).to_le_bytes();
    for (i, &b) in fields[..7].iter().enumerate() {
        if b != 0 {
            out[op] |= 1 << i;
            out.push(b);
        }
    }
}

// Index aligned blocks, then slide by a single byte on misses so insertions
// don't destroy all later matches. Never emit a copy on hash equality alone.
const BLOCK: usize = 16;
const SLOTS: usize = 65536;

fn slot(block: &[u8]) -> usize {
    let a = u64::from_le_bytes(block[..8].try_into().unwrap());
    let b = u64::from_le_bytes(block[8..16].try_into().unwrap());
    ((a ^ b.rotate_left(23)).wrapping_mul(0x9e3779b97f4a7c15) >> 48) as usize
}

pub(super) struct Base {
    bytes: Vec<u8>,
    blocks: Vec<u32>,
    pub offset: usize,
}

impl Base {
    pub fn new(bytes: &[u8], offset: usize) -> Self {
        let mut blocks = vec![u32::MAX; SLOTS.min((bytes.len() / BLOCK).next_power_of_two() * 2)];
        let mask = blocks.len() - 1;
        for (i, block) in bytes.as_chunks::<BLOCK>().0.iter().enumerate().rev() {
            blocks[slot(block) & mask] = (i * BLOCK) as u32;
        }
        Self {
            bytes: bytes.to_vec(),
            blocks,
            offset,
        }
    }

    pub fn encode(&self, target: &[u8]) -> Option<Vec<u8>> {
        let mut code = Vec::new();
        put_size(&mut code, self.bytes.len());
        put_size(&mut code, target.len());
        let mut literal = 0;
        let mut pos = 0;
        while pos + BLOCK <= target.len() {
            let tail = &target[pos..];
            let start = self.blocks[slot(tail) & (self.blocks.len() - 1)] as usize;
            if let Some(source) = self.bytes.get(start..) {
                if source[..BLOCK] == tail[..BLOCK] {
                    let len = BLOCK
                        + source[BLOCK..]
                            .iter()
                            .zip(&tail[BLOCK..])
                            .take_while(|(a, b)| a == b)
                            .count();
                    insert(&mut code, &target[literal..pos]);
                    copy(&mut code, start, len);
                    pos += len;
                    literal = pos;
                    continue;
                }
            }
            pos += 1;
        }
        if literal == 0 {
            return None;
        }
        insert(&mut code, &target[literal..]);
        Some(code)
    }
}
