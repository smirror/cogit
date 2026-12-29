mod common;

use cogit::object::{blob::Blob, HashKind, ObjectId};
use cogit::pack::{self, midx};
use cogit::repository::Repository;
use common::{success, success_with_input, Sandbox};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn fixture(kind: HashKind) -> (Sandbox, Repository) {
    let s = Sandbox::new();
    let (repo, _) = Repository::init_with_formats(&s.work, None, Some(kind)).unwrap();
    (s, repo)
}

fn loose(repo: &Repository, id: ObjectId) -> PathBuf {
    let hex = id.to_string();
    repo.git_dir()
        .join("objects")
        .join(&hex[..2])
        .join(&hex[2..])
}

fn verify_delta(s: &Sandbox, path: &Path, kind: u8) {
    let index = path.with_extension("idx");
    let report = success(
        s.git()
            .args(["verify-pack", "--object-format=sha256", "-v"])
            .arg(&index),
    );
    assert_eq!(
        success(s.cogit().args(["verify-pack", "-v"]).arg(&index)),
        report
    );
    let report = String::from_utf8(report).unwrap();
    let row = report
        .lines()
        .find(|line| line.split_whitespace().count() == 7)
        .unwrap();
    let offset: usize = row.split_whitespace().nth(4).unwrap().parse().unwrap();
    assert_eq!((fs::read(path).unwrap()[offset] >> 4) & 7, kind);
}

#[test]
fn sha256_git_ref_deltas_repack_as_standalone_offset_deltas_and_refresh_midx() {
    let (s, repo) = fixture(HashKind::Sha256);
    let store = repo.objects();
    let mut data: Vec<_> = (0u32..512)
        .flat_map(|i| Sha256::digest(i.to_be_bytes()))
        .collect();
    let blobs = [1, 2, 3].map(|n| {
        data[60] = n;
        let id = store.write_blob(&Blob::new(data.clone())).unwrap();
        (id, data.clone())
    });
    let ids: BTreeSet<_> = blobs.iter().map(|(id, _)| *id).collect();
    assert_eq!(pack::loose_ids(&repo).unwrap(), ids);
    let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
    let bytes = success_with_input(
        s.git()
            .args(["pack-objects", "--stdout", "--no-delta-base-offset"]),
        input.as_bytes(),
    );
    let out = success_with_input(
        s.git()
            .args(["index-pack", "--stdin", "--index-version=2,32"]),
        &bytes,
    );
    let hash = std::str::from_utf8(&out)
        .unwrap()
        .split_whitespace()
        .last()
        .unwrap();
    let dir = repo.git_dir().join("objects/pack");
    let native = dir.join(format!("pack-{hash}.pack"));
    for &id in &ids {
        fs::remove_file(loose(&repo, id)).unwrap();
    }
    verify_delta(&s, &native, 7);
    success(s.git().args(["multi-pack-index", "write"]));
    assert_eq!(midx::verify(&repo).unwrap(), ids.len());
    for (id, body) in &blobs {
        assert_eq!(store.read_blob(id).unwrap().content(), body);
    }

    let hash = pack::repack(&repo, &ids).unwrap();
    assert_eq!(hash.kind(), HashKind::Sha256);
    let ours = dir.join(format!("pack-{hash}.pack"));
    verify_delta(&s, &ours, 6);
    success(s.git().args(["multi-pack-index", "verify"]));
    assert_eq!(midx::verify(&repo).unwrap(), ids.len());
    fs::remove_file(native.with_extension("idx")).unwrap();
    fs::remove_file(native).unwrap();
    assert_eq!(midx::write(&repo).unwrap(), ids.len());
    assert_eq!(pack::packed_ids(&repo).unwrap(), ids);
    let independent = s.work.join("independent.idx");
    success(
        s.git()
            .args(["index-pack", "--index-version=2", "-o"])
            .arg(&independent)
            .arg(&ours),
    );
    assert_eq!(
        fs::read(independent).unwrap(),
        fs::read(ours.with_extension("idx")).unwrap()
    );
    for (id, body) in blobs {
        assert_eq!(
            success(s.git().args(["cat-file", "blob", &id.to_string()])),
            body
        );
    }
}

#[test]
fn sha256_checks_the_last_byte_of_ids_and_both_trailers() {
    let (_s, repo) = fixture(HashKind::Sha256);
    let id = repo
        .objects()
        .write_blob(&Blob::new(b"data".to_vec()))
        .unwrap();
    let hash = pack::repack(&repo, &[id].into()).unwrap();
    let path = repo.git_dir().join(format!("objects/pack/pack-{hash}.idx"));
    for file in [path.with_extension("pack"), path.clone()] {
        let mut bytes = fs::read(&file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&file, &bytes).unwrap();
        assert!(pack::packed_ids(&repo).is_err());
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(file, bytes).unwrap();
    }
    // Recompute the index checksum so only verification of the object can fail.
    let mut index = fs::read(&path).unwrap();
    index[8 + 256 * 4 + 31] ^= 1;
    let end = index.len() - 32;
    let (body, checksum) = index.split_at_mut(end);
    checksum.copy_from_slice(&Sha256::digest(body));
    fs::write(path, index).unwrap();
    assert!(pack::packed_ids(&repo).is_err());
}

#[test]
fn foreign_width_ids_loose_paths_pairs_and_midx_are_not_adopted() {
    for (kind, other) in [
        (HashKind::Sha1, HashKind::Sha256),
        (HashKind::Sha256, HashKind::Sha1),
    ] {
        let (_s, repo) = fixture(kind);
        let (_t, foreign) = fixture(other);
        let blob = Blob::new(b"same bytes".to_vec());
        let local = repo.objects().write_blob(&blob).unwrap();
        let wrong = foreign.objects().write_blob(&blob).unwrap();
        let dir = repo.git_dir().join("objects/pack");
        let source = foreign.git_dir().join("objects/pack");
        let pair = pack::repack(&foreign, &[wrong].into()).unwrap();
        midx::write(&foreign).unwrap();
        fs::create_dir_all(loose(&repo, wrong).parent().unwrap()).unwrap();
        fs::copy(loose(&foreign, wrong), loose(&repo, wrong)).unwrap();
        assert!(pack::loose_ids(&repo).is_err());
        assert!(pack::repack(&repo, &[local, wrong].into()).is_err());
        fs::remove_file(loose(&repo, wrong)).unwrap();
        pack::repack(&repo, &[local].into()).unwrap();
        fs::remove_file(loose(&repo, local)).unwrap();

        let path = dir.join("multi-pack-index");
        let bytes = fs::read(source.join("multi-pack-index")).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(midx::verify(&repo).is_err());
        assert!(midx::write(&repo).is_err());
        assert!(pack::repack(&repo, &BTreeSet::new()).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        // A foreign hint cannot override a valid local pair or block fallback.
        assert_eq!(
            repo.objects().read_blob(&local).unwrap().content(),
            blob.content()
        );
        fs::remove_file(path).unwrap();
        for ext in ["idx", "pack"] {
            fs::copy(
                source.join(format!("pack-{pair}.{ext}")),
                dir.join(format!("foreign.{ext}")),
            )
            .unwrap();
        }
        assert!(pack::packed_ids(&repo).is_err());
        assert!(pack::verify_pack(&repo, None, false).is_err());
        assert!(midx::write(&repo).is_err());
    }
}
