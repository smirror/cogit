//! Git uses the same biased base-128 integer for an OFS_DELTA distance and
//! the number of bytes to strip from the previous v4 index path. Unlike the
//! size in a delta program, the most significant group comes first.
use std::io;

/// The leading big-endian word of a record whose bounds are already checked.
pub(crate) fn word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

pub(crate) fn read(input: &mut &[u8]) -> io::Result<usize> {
    let mut value = 0usize;
    loop {
        let byte = input
            .split_off_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated Git offset"))?;
        value = value
            .checked_mul(128)
            .and_then(|high| high.checked_add(usize::from(byte & 127)))
            .ok_or_else(overflow)?;
        if byte & 128 == 0 {
            return Ok(value);
        }
        // A continuation shifts the next range past all shorter encodings:
        // 7f = 127, 80 00 = 128 (not another encoding of zero).
        value = value.checked_add(1).ok_or_else(overflow)?;
    }
}

fn overflow() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Git offset overflow")
}

pub(crate) fn write(out: &mut Vec<u8>, mut value: usize) {
    let start = out.len();
    out.push(value as u8 & 127);
    while value >= 128 {
        value = (value >> 7) - 1;
        out.push(value as u8 | 128);
    }
    out[start..].reverse();
}

#[test]
fn biased_ranges_and_truncation() {
    for (n, bytes) in [
        (0, &[0][..]),
        (127, &[127]),
        (128, &[128, 0]),
        (16511, &[255, 127]),
        (16512, &[128, 128, 0]),
    ] {
        let mut buf = Vec::new();
        write(&mut buf, n);
        assert_eq!(buf, bytes);
        buf.push(42);
        let mut rest = buf.as_slice();
        assert_eq!(read(&mut rest).unwrap(), n);
        assert_eq!(rest, [42]);
    }
    let mut largest = Vec::new();
    write(&mut largest, usize::MAX);
    assert_eq!(read(&mut largest.as_slice()).unwrap(), usize::MAX);
    assert!(read(&mut &[128][..]).is_err());
    assert!(read(&mut &[255; 32][..]).is_err());
}
