//! Self-contained PACK v2 streams. No repository reads during quarantine:
//! even a REF_DELTA whose base exists locally must find it in this stream.
use super::{
    charge, delta, invalid, kind_name, read, write, HashKind, ObjectId, Repository, MAX_COUNT,
    MAX_PACK, MAX_SIZE,
};
use std::collections::{BTreeMap, BTreeSet};
use std::io;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Base {
    Offset(usize),
    Id(ObjectId),
}

struct Ready {
    offset: usize,
    kind: u8,
    depth: usize,
    body: Vec<u8>,
}

pub(crate) fn decode(hash: HashKind, data: &[u8]) -> io::Result<BTreeMap<ObjectId, Vec<u8>>> {
    if data.len() > MAX_PACK || data.len() < 12 + hash.len() || !data.starts_with(b"PACK\0\0\0\x02")
    {
        return Err(invalid("invalid or excessive Git pack v2"));
    }
    let (pack, trailer) = data.split_at(data.len() - hash.len());
    if hash.digest(pack).as_bytes() != trailer {
        return Err(invalid("bad pack checksum"));
    }
    let count = u32::from_be_bytes(pack[8..12].try_into().unwrap()) as usize;
    if count > MAX_COUNT {
        return Err(invalid("too many packed objects"));
    }
    let mut input = &pack[12..];
    let mut ready = Vec::new();
    let mut waiting = BTreeMap::<Base, Vec<(usize, Vec<u8>)>>::new();
    // Charge bodies before inflation/application and headers before framing.
    // Delta programs have a separate aggregate limit, not a per-chain limit.
    let mut raw_budget = MAX_SIZE;
    let mut program_budget = MAX_SIZE;
    for _ in 0..count {
        let offset = pack.len() - input.len();
        let (kind, size) = read::header(&mut input)?;
        let base = match kind {
            1..=4 => {
                charge(&mut raw_budget, size)?;
                ready.push(Ready {
                    offset,
                    kind,
                    depth: 0,
                    body: read::inflate_one(&mut input, size)?,
                });
                continue;
            }
            6 => Base::Offset(read::distance(&mut input, offset)?),
            7 => {
                let bytes = input
                    .split_off(..hash.len())
                    .ok_or_else(|| invalid("short reference delta"))?;
                Base::Id(hash.from_slice(bytes)?)
            }
            _ => return Err(invalid("invalid pack object type")),
        };
        charge(&mut program_budget, size)?;
        let code = read::inflate_one(&mut input, size)?;
        waiting.entry(base).or_default().push((offset, code));
    }
    if !input.is_empty() {
        return Err(invalid("trailing pack data or incorrect count"));
    }

    // Wake each delta exactly once, including forward references. Only real
    // entry starts and IDs computed from complete objects can unlock a base.
    let mut objects = BTreeMap::new();
    while let Some(Ready {
        offset,
        kind,
        depth,
        body,
    }) = ready.pop()
    {
        let header = format!("{} {}\0", kind_name(kind), body.len());
        charge(&mut raw_budget, header.len())?;
        let raw = [header.as_bytes(), &body].concat();
        let id = hash.digest(&raw);
        if objects.insert(id, raw).is_some() {
            return Err(invalid("duplicate packed object"));
        }
        for key in [Base::Offset(offset), Base::Id(id)] {
            if let Some(children) = waiting.remove(&key) {
                if depth == read::MAX_DEPTH {
                    return Err(invalid("excessive pack delta chain"));
                }
                for (offset, code) in children {
                    ready.push(Ready {
                        offset,
                        kind,
                        depth: depth + 1,
                        body: delta::apply(&body, &code, &mut raw_budget)?,
                    });
                }
            }
        }
    }
    if !waiting.is_empty() {
        return Err(invalid("unresolved delta base (thin or cyclic pack)"));
    }
    Ok(objects)
}

pub(crate) fn encode(repo: &Repository, ids: &BTreeSet<ObjectId>) -> io::Result<Vec<u8>> {
    if ids.len() > MAX_COUNT {
        return Err(invalid("too many objects to pack"));
    }
    let mut writer = write::Writer::new(ids.len(), repo.hash_kind());
    let store = repo.objects();
    let mut budget = MAX_SIZE;
    for &id in ids {
        let raw = store.read_raw(&id)?;
        charge(&mut budget, raw.len())?;
        writer.add(id, &raw)?;
    }
    Ok(writer.finish_pack())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::blob::Blob;
    use flate2::{write::ZlibEncoder, Compression};
    use std::io::Write;

    fn pack(hash: HashKind, count: u32, entries: &[u8]) -> Vec<u8> {
        let mut data = b"PACK\0\0\0\x02".to_vec();
        data.extend(count.to_be_bytes());
        data.extend(entries);
        data.extend(hash.digest(&data).as_bytes());
        data
    }

    fn entry(entries: &mut Vec<u8>, header: &[u8], body: &[u8]) {
        entries.extend(header);
        let mut z = ZlibEncoder::new(entries, Compression::default());
        z.write_all(body).unwrap();
        z.finish().unwrap();
    }

    #[test]
    fn only_selected_objects_round_trip() {
        for hash in [HashKind::Sha1, HashKind::Sha256] {
            let root = tempfile::tempdir().unwrap();
            let (repo, _) = Repository::init_with_formats(root.path(), None, Some(hash)).unwrap();
            let store = repo.objects();
            let blob = Blob::new(vec![42; 300]);
            let id = store.write_blob(&blob).unwrap();
            store.write_blob(&Blob::new(vec![])).unwrap();
            let data = encode(&repo, &BTreeSet::from([id])).unwrap();
            assert_eq!(
                decode(hash, &data).unwrap(),
                BTreeMap::from([(id, blob.as_bytes())])
            );
            assert!(decode(hash, &encode(&repo, &BTreeSet::new()).unwrap())
                .unwrap()
                .is_empty());
        }
    }

    #[test]
    fn forward_reference_then_offset_delta() {
        for hash in [HashKind::Sha1, HashKind::Sha256] {
            let mut entries = vec![0x76];
            entries.extend(hash.digest(b"blob 1\0a").as_bytes());
            entry(&mut entries, &[], &[1, 2, 0x90, 1, 1, b'b']);
            assert!(decode(hash, &pack(hash, 1, &entries)).is_err());
            let distance = entries.len() as u8;
            entry(&mut entries, &[0x66, distance], &[2, 3, 0x90, 2, 1, b'c']);
            entry(&mut entries, &[0x31], b"a");
            let objects = decode(hash, &pack(hash, 3, &entries)).unwrap();
            assert_eq!(objects.len(), 3);
            assert_eq!(objects[&hash.digest(b"blob 3\0abc")], b"blob 3\0abc");
            entries[distance as usize + 1] -= 1;
            assert!(decode(hash, &pack(hash, 3, &entries)).is_err());
        }
    }

    #[test]
    fn rejects_truncation_damage_sizes_counts_and_duplicates() {
        let hash = HashKind::Sha1;
        let mut entries = Vec::new();
        entry(&mut entries, &[0x31], b"a");
        let mut data = pack(hash, 1, &entries);
        for end in 0..data.len() {
            assert!(decode(hash, &data[..end]).is_err());
        }
        *data.last_mut().unwrap() ^= 1;
        assert!(decode(hash, &data).is_err());
        for count in [0, 2] {
            assert!(decode(hash, &pack(hash, count, &entries)).is_err());
        }
        assert!(decode(hash, &pack(hash, 2, &entries.repeat(2))).is_err());
        let last = entries.len() - 1;
        assert!(decode(hash, &pack(hash, 1, &entries[..last])).is_err());
        entries[last] ^= 1;
        assert!(decode(hash, &pack(hash, 1, &entries)).is_err());
        for header in [&[0x30][..], &[0x32], &[0xb1, 0]] {
            let mut bad = Vec::new();
            entry(&mut bad, header, b"a");
            assert!(decode(hash, &pack(hash, 1, &bad)).is_err());
        }
    }

    #[test]
    fn charges_delta_target_before_expansion() {
        let hash = HashKind::Sha1;
        let mut entries = Vec::new();
        entry(&mut entries, &[0x31], b"a");
        let mut code = vec![1];
        delta::put_size(&mut code, MAX_SIZE);
        let header = [0x60 | code.len() as u8, entries.len() as u8];
        entry(&mut entries, &header, &code);
        let err = decode(hash, &pack(hash, 2, &entries)).unwrap_err();
        assert_eq!(err.to_string(), "pack expansion limit exceeded");
    }

    #[test]
    fn limits_delta_depth() {
        let hash = HashKind::Sha1;
        let mut entries = Vec::new();
        entry(&mut entries, &[0x31], &[0]);
        let mut previous = 0;
        for i in 1..=read::MAX_DEPTH + 1 {
            let start = entries.len();
            entry(
                &mut entries,
                &[0x64, (start - previous) as u8],
                &[1, 1, 1, i as u8],
            );
            previous = start;
            if i >= read::MAX_DEPTH {
                assert_eq!(
                    decode(hash, &pack(hash, i as u32 + 1, &entries)).is_ok(),
                    i == read::MAX_DEPTH
                );
            }
        }
    }
}
