//! Git pkt-lines count the four hexadecimal header bytes, except for controls.
use crate::index::invalid;
use std::io::{self, Read, Write};

const MAX: usize = 65520;
pub(super) const FLUSH: &[u8] = b"0000";

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Packet {
    Data(Vec<u8>),
    Flush,
    Delimiter,
    End,
}

pub(super) fn send(out: &mut impl Write, data: &[u8]) -> io::Result<()> {
    if data.len() > MAX - 4 {
        return Err(invalid("oversized protocol packet"));
    }
    write!(out, "{:04x}", data.len() + 4)?;
    out.write_all(data)
}

pub(super) fn read(input: &mut impl Read) -> io::Result<Packet> {
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let mut len = 0;
    for byte in header {
        let digit = (byte as char)
            .to_digit(16)
            .ok_or_else(|| invalid("bad packet length"))?;
        len = len * 16 + digit as usize;
    }
    match len {
        0 => Ok(Packet::Flush),
        1 => Ok(Packet::Delimiter),
        2 => Ok(Packet::End),
        4..=MAX => {
            let mut data = vec![0; len - 4];
            input.read_exact(&mut data)?;
            Ok(Packet::Data(data))
        }
        _ => Err(invalid("invalid protocol packet length")),
    }
}

/// Text-only sections are flush terminated. Do not strip LF in binary pack data.
pub(super) fn lines(input: &mut impl Read) -> io::Result<Vec<String>> {
    let mut result = Vec::new();
    let mut remaining = 4 * 1024 * 1024usize;
    loop {
        match read(input)? {
            Packet::Flush => return Ok(result),
            Packet::Data(mut bytes) => {
                remaining = remaining
                    .checked_sub(bytes.len() + 4)
                    .ok_or_else(|| invalid("oversized ref advertisement"))?;
                if bytes.last() == Some(&b'\n') {
                    bytes.pop();
                }
                if bytes.is_empty() || bytes.contains(&b'\n') || result.len() >= 65536 {
                    return Err(invalid("invalid protocol line"));
                }
                result.push(
                    String::from_utf8(bytes)
                        .map_err(|_| invalid("expected UTF-8 protocol line"))?,
                );
            }
            _ => return Err(invalid("unexpected protocol control")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fragmented<'a>(&'a [u8]);
    impl Read for Fragmented<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.0.read(&mut out[..1])
        }
    }
    #[test]
    fn fragmented_binary_and_controls() {
        let mut buf = vec![];
        send(&mut buf, b"a\0\n").unwrap();
        buf.extend_from_slice(b"000100020000");
        let mut input = Fragmented(&buf);
        assert_eq!(read(&mut input).unwrap(), Packet::Data(b"a\0\n".to_vec()));
        assert_eq!(read(&mut input).unwrap(), Packet::Delimiter);
        assert_eq!(read(&mut input).unwrap(), Packet::End);
        assert_eq!(read(&mut input).unwrap(), Packet::Flush);
    }
    #[test]
    fn truncation_is_not_a_flush() {
        for mut bad in [
            b"000".as_slice(),
            b"+004",
            b"ffff",
            b"0003",
            b"0007x",
            b"0005a",
            b"0001",
        ] {
            assert!(lines(&mut bad).is_err());
        }
    }
}
