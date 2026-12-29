mod common;

use cogit::object::{blob::Blob, ObjectId};
use cogit::pack;
use cogit::repository::Repository;
use common::{failure, success, success_with_input, Sandbox};
use flate2::{write::ZlibEncoder, Compression, Crc};
use sha1::{Digest, Sha1};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn fixture() -> (Sandbox, Repository) {
    let s = Sandbox::new();
    let (repo, _) = Repository::init(&s.work).unwrap();
    (s, repo)
}

fn loose(repo: &Repository, id: ObjectId) -> PathBuf {
    let hex = id.to_string();
    repo.git_dir()
        .join("objects")
        .join(&hex[..2])
        .join(&hex[2..])
}

fn dir(repo: &Repository) -> PathBuf {
    repo.git_dir().join("objects/pack")
}

fn strip_loose(repo: &Repository) {
    for id in pack::loose_ids(repo).unwrap() {
        fs::remove_file(loose(repo, id)).unwrap();
    }
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap().trim().to_owned()
}

// Inserting near the front and changing the middle leaves long matches at
// different offsets. The source isn't a repetition a single zlib stream can hide.
fn versions(repo: &Repository) -> Vec<(ObjectId, Vec<u8>)> {
    let mut data: Vec<_> = (0u32..4096)
        .flat_map(|n| Sha1::digest(n.to_be_bytes()))
        .collect();
    let mut versions = Vec::new();
    for n in 0..4 {
        data.insert(17, n);
        data[30000] = n;
        let id = repo.objects().write_blob(&Blob::new(data.clone())).unwrap();
        versions.push((id, data.clone()));
    }
    versions
}

fn verify(s: &Sandbox, path: &Path) -> String {
    success(
        s.git()
            .args(["index-pack", "--verify", "--strict"])
            .arg(path),
    );
    let idx = path.with_extension("idx");
    let expected = success(s.git().args(["verify-pack", "-v"]).arg(&idx));
    assert_eq!(
        success(s.cogit().args(["verify-pack", "-v"]).arg(&idx)),
        expected
    );
    assert!(success(s.cogit().arg("verify-pack").arg(path)).is_empty());
    text(expected)
}

#[test]
fn git_indexes_verifies_and_reads_cogit_packs_including_real_deltas_and_tags() {
    let (s, repo) = fixture();
    let blobs = versions(&repo);
    let tree = text(success_with_input(
        s.git().arg("mktree"),
        format!("100644 blob {}\tfile\n", blobs[0].0).as_bytes(),
    ));
    let commit = text(success(s.git().args(["commit-tree", &tree, "-m", "test"])));
    success(
        s.git()
            .args(["tag", "-a", "v1", "-m", "annotation", &commit]),
    );
    let tag = text(success(s.git().args(["rev-parse", "refs/tags/v1"])));
    let ids = pack::loose_ids(&repo).unwrap();
    let expected_tag = repo.objects().read_raw(&tag.parse().unwrap()).unwrap();
    let report = success(s.cogit().arg("pack"));
    assert_eq!(report, success(s.cogit().arg("pack")));
    assert_eq!(pack::loose_ids(&repo).unwrap(), ids);
    assert_eq!(pack::packed_ids(&repo).unwrap(), ids);
    let path = dir(&repo).join(format!("pack-{}.pack", pack::repack(&repo, &ids).unwrap()));
    assert_eq!(fs::read_dir(dir(&repo)).unwrap().count(), 2);
    assert!(fs::metadata(&path).unwrap().len() < 2 * blobs[0].1.len() as u64);
    strip_loose(&repo);
    let listing = verify(&s, &path);
    assert!(listing.contains("chain length = 1"), "{listing}");
    // Git recomputes the same fanout, IDs, CRCs, offsets and both checksums.
    let independent = s.work.join("independent.idx");
    success(
        s.git()
            .args(["index-pack", "--index-version=2", "-o"])
            .arg(&independent)
            .arg(&path),
    );
    assert_eq!(
        fs::read(independent).unwrap(),
        fs::read(path.with_extension("idx")).unwrap()
    );
    for id in ids {
        let git = success(s.git().args(["cat-file", "-p", &id.to_string()]));
        assert_eq!(
            success(s.cogit().args(["cat-file", "-p", &id.to_string()])),
            git
        );
    }
    assert_eq!(
        repo.objects().read_raw(&tag.parse().unwrap()).unwrap(),
        expected_tag
    );
    assert_eq!(
        repo.objects().read_blob(&blobs[0].0).unwrap().content(),
        blobs[0].1
    );
}

#[test]
fn git_ref_and_offset_deltas_and_large_offset_table_work_without_loose_bases() {
    for offset in [false, true] {
        let (s, repo) = fixture();
        let blobs = versions(&repo);
        let ids: String = blobs.iter().map(|(id, _)| format!("{id}\n")).collect();
        let flag = if offset {
            "--delta-base-offset"
        } else {
            "--no-delta-base-offset"
        };
        let bytes = success_with_input(
            s.git().args(["pack-objects", "--stdout", flag]),
            ids.as_bytes(),
        );
        let out = text(success_with_input(
            s.git()
                .args(["index-pack", "--stdin", "--index-version=2,32"]),
            &bytes,
        ));
        let hash = out.split_whitespace().last().unwrap();
        let path = dir(&repo).join(format!("pack-{hash}.pack"));
        strip_loose(&repo);
        let listing = verify(&s, &path);
        let line = listing
            .lines()
            .find(|line| line.split_whitespace().count() == 7)
            .unwrap();
        let words: Vec<_> = line.split_whitespace().collect();
        let start: usize = words[4].parse().unwrap();
        assert_eq!((bytes[start] >> 4) & 7, if offset { 6 } else { 7 });
        for (id, data) in blobs {
            for mut cmd in [s.git(), s.cogit()] {
                assert_eq!(success(cmd.args(["cat-file", "-p", &id.to_string()])), data);
            }
        }
        // Retain a delta target but NOT its base. The new pair must stand alone.
        let target: ObjectId = words[0].parse().unwrap();
        let retained = BTreeSet::from([target]);
        let new = pack::repack(&repo, &retained).unwrap();
        fs::remove_file(path.with_extension("idx")).unwrap();
        fs::remove_file(path).unwrap();
        verify(&s, &dir(&repo).join(format!("pack-{new}.pack")));
        assert_eq!(pack::packed_ids(&repo).unwrap(), retained);
        assert_eq!(
            success(s.cogit().args(["cat-file", "-p", words[0]])),
            success(s.git().args(["cat-file", "-p", words[0]]))
        );
    }
}

#[test]
fn loose_corruption_is_never_hidden_and_pack_corruption_is_not_a_miss() {
    let (s, repo) = fixture();
    let id = repo
        .objects()
        .write_blob(&Blob::new(b"expected".to_vec()))
        .unwrap();
    let ids = BTreeSet::from([id]);
    let hash = pack::repack(&repo, &ids).unwrap();
    let path = dir(&repo).join(format!("pack-{hash}.pack"));
    fs::write(loose(&repo, id), b"bad").unwrap();
    assert!(repo.objects().read(&id).is_err());
    failure(s.cogit().arg("pack"));
    strip_loose(&repo);
    assert!(repo.objects().read(&id).is_ok());
    for file in [&path, &path.with_extension("idx")] {
        let data = fs::read(file).unwrap();
        for len in [0, 7, data.len() - 1, data.len()] {
            let mut damaged = data[..len].to_vec();
            if len == data.len() {
                *damaged.last_mut().unwrap() ^= 1;
            }
            fs::write(file, &damaged).unwrap();
            assert!(pack::packed_ids(&repo).is_err());
            assert!(repo.objects().read(&id).is_err());
            failure(s.cogit().arg("pack"));
            assert_eq!(fs::read(file).unwrap(), damaged);
        }
        fs::write(file, data).unwrap();
    }
    fs::remove_file(&path).unwrap();
    assert!(pack::packed_ids(&repo).is_err());
}

// Independently frame arbitrary entries with correct outer hashes and CRCs, so
// rejection exercises the decoder rather than merely the pack trailer check.
fn pair(repo: &Repository, records: &[(ObjectId, Vec<u8>)]) -> PathBuf {
    let mut data = b"PACK\0\0\0\x02".to_vec();
    data.extend_from_slice(&(records.len() as u32).to_be_bytes());
    let mut rows = Vec::new();
    for (id, bytes) in records {
        let mut crc = Crc::new();
        crc.update(bytes);
        rows.push((*id, crc.sum(), data.len() as u32));
        data.extend_from_slice(bytes);
    }
    rows.sort();
    let mut idx = b"\xfftOc\0\0\0\x02".to_vec();
    for i in 0..=255 {
        let count = rows.iter().filter(|row| row.0.as_bytes()[0] <= i).count();
        idx.extend_from_slice(&(count as u32).to_be_bytes());
    }
    for row in &rows {
        idx.extend_from_slice(row.0.as_bytes());
    }
    for row in &rows {
        idx.extend_from_slice(&row.1.to_be_bytes());
    }
    for row in &rows {
        idx.extend_from_slice(&row.2.to_be_bytes());
    }
    let hash = Sha1::digest(&data);
    data.extend_from_slice(&hash);
    idx.extend_from_slice(&hash);
    idx.extend_from_slice(&Sha1::digest(&idx));
    let path = dir(repo).join("input.idx");
    fs::write(path.with_extension("pack"), data).unwrap();
    fs::write(&path, idx).unwrap();
    path
}

fn entry(header: &[u8], body: &[u8]) -> Vec<u8> {
    let mut z = ZlibEncoder::new(header.to_vec(), Compression::default());
    z.write_all(body).unwrap();
    z.finish().unwrap()
}

fn reference(base: ObjectId, code: &[u8]) -> Vec<u8> {
    assert!(code.len() < 16);
    let mut header = vec![0x70 | code.len() as u8];
    header.extend_from_slice(base.as_bytes());
    entry(&header, code)
}

#[test]
fn verify_pack_reports_immediate_parents_in_physical_order() {
    let (s, repo) = fixture();
    let [a, b, c] = [b"abc", b"bc!", b"c!!"].map(|bytes| Blob::new(bytes.to_vec()).object_id());
    let append = [3, 3, 0x91, 1, 2, 1, b'!'];
    // The first entry depends on the second, which depends on the third.
    let idx = pair(
        &repo,
        &[
            (c, reference(b, &append)),
            (b, reference(a, &append)),
            (a, entry(&[0x33], b"abc")),
        ],
    );
    let expected = success(s.git().args(["verify-pack", "-v"]).arg(&idx));
    assert_eq!(
        success(s.cogit().args(["verify-pack", "--verbose"])),
        expected
    );
    let report = text(expected);
    let first: Vec<_> = report.lines().next().unwrap().split_whitespace().collect();
    assert_eq!(first[0], c.to_string());
    assert_eq!(first[2], "7"); // program bytes, not the three-byte blob
    assert_eq!(&first[4..], &["12", "2", &b.to_string()]);
    assert!(report.contains("chain length = 2: 1 object"));
    let relative = ".cogit/objects/pack/input.pack";
    assert_eq!(
        success(s.cogit().args(["verify-pack", "-v", relative])),
        success(s.git().args(["verify-pack", "-v", relative]))
    );
}

#[test]
fn verify_pack_never_prints_partial_success_or_uses_loose_copies() {
    let (s, repo) = fixture();
    failure(s.cogit().arg("verify-pack"));
    let path = pair(&repo, &[]);
    let empty = verify(&s, &path.with_extension("pack"));
    assert!(empty.ends_with(".pack: ok"));
    let blob = Blob::new(b"abc".to_vec());
    let id = repo.objects().write_blob(&blob).unwrap();
    let good = pair(&repo, &[(id, entry(&[0x33], blob.content()))]);
    let good_bytes = fs::read(&good).unwrap();
    // A second pack has valid CRCs and outer checksums but the wrong object.
    let first = dir(&repo).join("first.idx");
    for ext in ["idx", "pack"] {
        fs::copy(good.with_extension(ext), first.with_extension(ext)).unwrap();
    }
    let expected = success(s.git().args(["verify-pack", "-v"]).arg(&first).arg(&good));
    assert_eq!(success(s.cogit().args(["verify-pack", "-v"])), expected);
    // Git's strict index-pack may consult every copy in the object store.
    // Capture its result before introducing a deliberately inconsistent copy.
    let verified = verify(&s, &first.with_extension("pack"));
    pair(&repo, &[(id, entry(&[0x33], b"bad"))]);
    assert_eq!(
        text(success(s.cogit().args(["verify-pack", "-v"]).arg(&first))),
        verified
    );
    failure(s.cogit().args(["verify-pack", "-v"]).arg(&good));
    failure(s.cogit().args(["verify-pack", "-v"]));
    failure(s.cogit().arg("verify-pack"));
    assert_eq!(fs::read(&first).unwrap(), good_bytes);
    assert_eq!(repo.objects().read_blob(&id).unwrap().content(), b"abc");
    for ext in ["idx", "pack"] {
        fs::copy(
            first.with_extension(ext),
            s.work.join("outside").with_extension(ext),
        )
        .unwrap();
    }
    for path in [
        "outside.idx",
        ".cogit/objects/pack/missing.idx",
        ".cogit/objects/pack/first.txt",
    ] {
        failure(s.cogit().args(["verify-pack", "-v", path]));
    }
}

#[test]
fn rejects_broken_headers_zlib_checksums_index_tables_and_wrong_ids() {
    let (_s, repo) = fixture();
    let id = Blob::new(b"abc".to_vec()).object_id();
    let good = entry(&[0x33], b"abc");
    let mut trailing = good.clone();
    trailing.push(0);
    for bad in [
        good[..good.len() - 1].to_vec(),
        trailing,
        entry(&[0x32], b"abc"),
        entry(&[0x34], b"abc"),
        entry(&[0x53], b"abc"),
        entry(&[0x23], b"abc"),
        entry(&[0x33], b"abd"),
        vec![0xb0, 0xff, 0xff, 0xff, 0x7f],
        vec![0xb0; 40],
        vec![0x63, 0],
        vec![0x63, 1],
        vec![0x63, 13],
        vec![0x73],
    ] {
        pair(&repo, &[(id, bad)]);
        assert!(repo.objects().read_raw(&id).is_err());
    }
    let path = pair(&repo, &[(id, good)]);
    assert!(repo.objects().read_raw(&id).is_ok());
    let idx = fs::read(&path).unwrap();
    for pos in [0, 7, 8, 1028, 1033, 1052, 1056, 1059, 1060] {
        let mut bytes = idx[..idx.len() - 20].to_owned();
        bytes[pos] ^= 0x80;
        bytes.extend_from_slice(&Sha1::digest(&bytes));
        fs::write(&path, &bytes).unwrap();
        assert!(
            pack::packed_ids(&repo).is_err(),
            "accepted changed index at {pos}"
        );
    }
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    assert!(pack::packed_ids(&repo).is_err());
}

#[test]
fn forward_ref_delta_works_but_not_thin_cyclic_or_invalid_programs() {
    let (_s, repo) = fixture();
    let base = Blob::new(b"abc".to_vec());
    let a = base.object_id();
    let b = Blob::new(b"bc!".to_vec()).object_id();
    let plain = entry(&[0x33], b"abc");
    let valid = reference(a, &[3, 3, 0x91, 1, 2, 1, b'!']);
    pair(&repo, &[(b, valid.clone()), (a, plain.clone())]);
    assert_eq!(repo.objects().read_blob(&b).unwrap().content(), b"bc!");
    for code in [
        &[0, 3, 3, b'b', b'c', b'!'][..],
        &[3, 2, 3, b'b', b'c', b'!'],
        &[3, 3, 0],
        &[3, 3, 0x91, 2, 3],
        &[3, 3, 0x80],
        &[3, 3, 0xff],
        &[3, 3, 3, b'b'],
        &[3, 3, 1, b'b'],
        &[3, 0xff, 0xff, 0xff, 0xff, 1],
    ] {
        pair(&repo, &[(b, reference(a, code)), (a, plain.clone())]);
        assert!(repo.objects().read_raw(&b).is_err(), "accepted {code:?}");
    }
    pair(
        &repo,
        &[(b, valid.clone()), (a, reference(b, &[3, 3, 0x90, 3]))],
    );
    assert!(repo.objects().read_raw(&b).is_err());
    pair(&repo, &[(b, valid)]);
    repo.objects().write_blob(&base).unwrap();
    assert!(
        repo.objects().read_raw(&b).is_err(),
        "external loose base accepted"
    );
}

#[cfg(unix)]
#[test]
fn never_follow_pack_directory_index_pack_or_loose_symlinks() {
    use std::os::unix::fs::symlink;
    let (s, repo) = fixture();
    let id = repo.objects().write_blob(&Blob::new(vec![])).unwrap();
    let hash = pack::repack(&repo, &BTreeSet::from([id])).unwrap();
    let path = dir(&repo).join(format!("pack-{hash}.pack"));
    let outside = s.work.join("elsewhere");
    for file in [
        loose(&repo, id),
        path.with_extension("idx"),
        path,
        dir(&repo),
    ] {
        fs::rename(&file, &outside).unwrap();
        symlink(&outside, &file).unwrap();
        assert!(repo.objects().read(&id).is_err());
        failure(s.cogit().arg("pack"));
        fs::remove_file(&file).unwrap();
        fs::rename(&outside, &file).unwrap();
        strip_loose(&repo);
        assert!(repo.objects().read(&id).is_ok());
    }
}

#[test]
fn bounded_delta_chains_and_the_implicit_64k_copy_length() {
    let (_s, repo) = fixture();
    let mut bytes = vec![1; 65536];
    let id = Blob::new(bytes.clone()).object_id();
    let mut records = vec![(id, entry(&[0xb0, 0x80, 0x20], &bytes))];
    for n in 1..=65 {
        let previous = records.last().unwrap().0;
        bytes.truncate(65536);
        bytes.push(n);
        let id = Blob::new(bytes.clone()).object_id();
        let len_low = if n == 1 { 0x80 } else { 0x81 };
        let code = [len_low, 0x80, 4, 0x81, 0x80, 4, 0x80, 1, n];
        records.push((id, reference(previous, &code)));
    }
    pair(&repo, &records);
    assert_eq!(
        repo.objects().read_blob(&records[64].0).unwrap().content()[65536],
        64
    );
    assert!(repo.objects().read_raw(&records[65].0).is_err());
}

#[test]
fn repacking_multiple_sources_preserves_old_pairs_and_never_publishes_missing_ids() {
    let (s, repo) = fixture();
    let mut ids = BTreeSet::new();
    for n in 0..2 {
        let id = repo.objects().write_blob(&Blob::new(vec![n])).unwrap();
        pack::repack(&repo, &BTreeSet::from([id])).unwrap();
        strip_loose(&repo);
        ids.insert(id);
    }
    ids.insert(repo.objects().write_blob(&Blob::new(vec![2])).unwrap());
    success(s.cogit().arg("pack"));
    assert_eq!(pack::packed_ids(&repo).unwrap(), ids);
    ids.insert(ObjectId::from_bytes([5; 20]));
    assert!(pack::repack(&repo, &ids).is_err());
    assert_eq!(fs::read_dir(dir(&repo)).unwrap().count(), 6);
}
