//! Only the physical path encoding changes. Stage ordering, path validation
//! and the 12-bit length field always refer to the reconstructed byte name.
use super::invalid;
use crate::offset;
use std::io;

// A tiny suffix can repeat a very long prefix many times. Bound expanded
// names per physical v4 index, on both read and write, before allocating.
const MAX_EXPANDED: usize = 128 * 1024 * 1024;

pub(super) struct Names {
    compressed: bool,
    remaining: usize,
}

impl Names {
    pub fn new(version: u32) -> Self {
        Self {
            compressed: version == 4,
            remaining: MAX_EXPANDED,
        }
    }

    fn charge(&mut self, len: usize) -> io::Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(len)
            .ok_or_else(|| invalid("expanded v4 index paths exceed 128 MiB"))?;
        Ok(())
    }

    /// Return the reconstructed path and byte length of this entire entry.
    pub fn read(
        &mut self,
        entry: &[u8],
        start: usize,
        flags: u16,
        previous: &[u8],
    ) -> io::Result<(Vec<u8>, usize)> {
        let mut input = &entry[start..];
        let prefix = if self.compressed {
            let remove = offset::read(&mut input)?;
            let keep = previous
                .len()
                .checked_sub(remove)
                .ok_or_else(|| invalid("v4 index strips more than the previous path"))?;
            &previous[..keep]
        } else {
            &[]
        };
        let n = input
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| invalid("unterminated index path"))?;
        let len = prefix
            .len()
            .checked_add(n)
            .ok_or_else(|| invalid("index path overflow"))?;
        if len.min(0xfff) != usize::from(flags & 0x0fff) {
            return Err(invalid("bad index path length"));
        }
        let end = entry.len() - input.len() + n + 1;
        let size = if self.compressed {
            self.charge(len)?;
            end
        } else {
            let padded = end.next_multiple_of(8);
            if padded > entry.len() || entry[end..padded].iter().any(|&b| b != 0) {
                return Err(invalid("bad index path padding"));
            }
            padded
        };
        Ok(([prefix, &input[..n]].concat(), size))
    }

    pub fn write(
        &mut self,
        out: &mut Vec<u8>,
        start: usize,
        path: &[u8],
        previous: &[u8],
    ) -> io::Result<()> {
        if self.compressed {
            self.charge(path.len())?;
            let common = path
                .iter()
                .zip(previous)
                .take_while(|(a, b)| a == b)
                .count();
            offset::write(out, previous.len() - common);
            out.extend_from_slice(&path[common..]);
            out.push(0);
        } else {
            out.extend_from_slice(path);
            out.resize(start + (out.len() - start + 1).next_multiple_of(8), 0);
        }
        Ok(())
    }
}

#[test]
fn bound_repeated_prefixes_before_materializing_or_writing() {
    // Two physical bytes can reproduce the entire previous name.
    let mut reader = Names {
        compressed: true,
        remaining: 5,
    };
    assert_eq!(reader.read(&[0, 0], 0, 4, b"same").unwrap().0, b"same");
    assert!(reader.read(&[0, 0], 0, 4, b"same").is_err());
    let mut writer = Names {
        compressed: true,
        remaining: 3,
    };
    let mut out = Vec::new();
    assert!(writer.write(&mut out, 0, b"same", b"same").is_err());
    assert!(out.is_empty());
}
