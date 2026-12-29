mod common;

use cogit::object::{blob::Blob, ObjectId};
use cogit::pack::{self, midx};
use cogit::repository::Repository;
use common::{failure, success, success_with_input, Sandbox};
use sha1::{Digest, Sha1};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

const WRITE: [&str; 2] = ["multi-pack-index", "write"];
const VERIFY: [&str; 2] = ["multi-pack-index", "verify"];

fn fixture() -> (Sandbox, Repository, PathBuf) {
    let s = Sandbox::new();
    let (repo, _) = Repository::init(&s.work).unwrap();
    let path = repo.git_dir().join("objects/pack/multi-pack-index");
    (s, repo, path)
}

fn blob(repo: &Repository, value: &[u8]) -> ObjectId {
    repo.objects()
        .write_blob(&Blob::new(value.to_vec()))
        .unwrap()
}

fn loose(repo: &Repository, id: ObjectId) -> PathBuf {
    let hex = id.to_string();
    repo.git_dir()
        .join("objects")
        .join(&hex[..2])
        .join(&hex[2..])
}

fn strip(repo: &Repository) {
    for id in pack::loose_ids(repo).unwrap() {
        fs::remove_file(loose(repo, id)).unwrap();
    }
}

fn pair(repo: &Repository, ids: &[ObjectId]) -> PathBuf {
    let hash = pack::repack(repo, &ids.iter().copied().collect()).unwrap();
    repo.git_dir().join(format!("objects/pack/pack-{hash}.idx"))
}

fn git_pair(s: &Sandbox, ids: &[ObjectId]) {
    let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
    success_with_input(
        s.git()
            .args(["pack-objects", "--threads=1", ".cogit/objects/pack/pack"]),
        input.as_bytes(),
    );
}

fn compare(s: &Sandbox, ids: &[ObjectId]) {
    for id in ids {
        let args = ["cat-file", "-p", &id.to_string()];
        let expected = success(s.git().args(args));
        assert_eq!(success(s.cogit().args(args)), expected);
    }
}

#[test]
fn git_and_cogit_accept_each_others_index_and_different_duplicate_choices() {
    let (s, repo, path) = fixture();
    let config = fs::read(repo.git_dir().join("config")).unwrap();
    failure(s.cogit().args(WRITE));
    assert!(!path.exists());
    let a = blob(&repo, b"first");
    let b = blob(&repo, b"common\0blob");
    let c = blob(&repo, b"last");
    let first = pair(&repo, &[a, b]);
    // Git's PNAM is a list of variable-length basenames, not hash slots.
    let one = first.with_file_name("first.idx");
    for ext in ["pack", "idx"] {
        fs::rename(first.with_extension(ext), one.with_extension(ext)).unwrap();
    }
    let two = pair(&repo, &[b, c]);
    strip(&repo);
    // Native Git deliberately selects the later pack, not our first copy.
    let later = one.max(two).with_extension("pack");
    success(
        s.git()
            .args(WRITE)
            .arg("--preferred-pack")
            .arg(later.file_name().unwrap()),
    );
    let native = fs::read(&path).unwrap();
    let report = success(s.cogit().args(VERIFY));
    assert_eq!(report, b"multi-pack-index: 3 objects\n");
    assert_eq!(fs::read(&path).unwrap(), native);
    compare(&s, &[a, b, c]);
    assert_eq!(success(s.cogit().args(WRITE)), report);
    let ours = fs::read(&path).unwrap();
    assert_ne!(ours, native);
    success(s.git().args(VERIFY));
    compare(&s, &[a, b, c]);
    success(s.cogit().args(WRITE));
    assert_eq!(fs::read(&path).unwrap(), ours);
    assert_eq!(fs::read(repo.git_dir().join("config")).unwrap(), config);
}

#[test]
fn hit_skips_unrelated_indexes_but_full_verification_never_does() {
    let (s, repo, path) = fixture();
    let mut pairs = [b"first".as_slice(), b"second"].map(|value| {
        let id = blob(&repo, value);
        (pair(&repo, &[id]), id, value)
    });
    pairs.sort();
    strip(&repo);
    let store = repo.objects();
    let (_, id, value) = pairs[1];
    assert_eq!(store.read_blob(&id).unwrap().content(), value);
    success(s.git().args(WRITE));
    let original = fs::read(&path).unwrap();
    let unrelated = &pairs[0].0;
    let saved = fs::read(unrelated).unwrap();
    fs::write(unrelated, b"broken earlier index").unwrap();
    assert_eq!(store.read_blob(&id).unwrap().content(), value);
    assert_eq!(
        success(s.cogit().args(["cat-file", "-p", &id.to_string()])),
        value
    );
    failure(s.cogit().args(VERIFY));
    failure(s.cogit().args(WRITE));
    failure(s.cogit().args(["check", "--full"]));
    assert_eq!(fs::read(&path).unwrap(), original);
    // Both packs have exactly one object at offset 12. Even a checksummed
    // hint at offset 13 must go through the original, failing traversal.
    let mut changed = original.clone();
    let end = changed.len() - 20;
    changed[end - 1] = 13;
    changed[end - 9] = 13;
    seal(&mut changed);
    fs::write(s.work.join("changed"), changed).unwrap();
    fs::rename(s.work.join("changed"), &path).unwrap();
    assert!(store.read_blob(&id).is_err());
    fs::rename(&path, s.work.join("saved")).unwrap();
    assert!(store.read_blob(&id).is_err()); // old traversal really visits the first pair
    fs::write(unrelated, saved).unwrap();
    assert_eq!(store.read_blob(&id).unwrap().content(), value);
    success(s.cogit().args(WRITE));
    assert_eq!(store.read_blob(&id).unwrap().content(), value);
    fs::write(loose(&repo, id), b"broken loose copy").unwrap();
    assert!(store.read_blob(&id).is_err());
    failure(s.cogit().args(["cat-file", "-p", &id.to_string()]));
    failure(s.cogit().args(["gc", "--apply"]));
}

#[test]
fn stale_hits_misses_and_missing_pair_members_use_the_live_store() {
    let (s, repo, path) = fixture();
    let a = blob(&repo, b"a");
    let b = blob(&repo, b"b");
    let first = pair(&repo, &[a]);
    success(s.cogit().args(WRITE));
    let store = repo.objects();
    fs::remove_file(loose(&repo, a)).unwrap();
    assert_eq!(store.read_blob(&a).unwrap().content(), b"a");
    git_pair(&s, &[a, b]);
    strip(&repo);
    failure(s.cogit().args(VERIFY));
    assert_eq!(store.read_blob(&b).unwrap().content(), b"b");
    let original = fs::read(&path).unwrap();
    for file in [first.clone(), first.with_extension("pack")] {
        let moved = s.work.join("moved");
        fs::rename(&file, &moved).unwrap();
        assert!(store.read_blob(&a).is_err());
        failure(s.cogit().args(VERIFY));
        failure(s.cogit().args(WRITE));
        symlink(&moved, &file).unwrap();
        assert!(store.read_blob(&a).is_err());
        failure(s.cogit().args(WRITE));
        fs::remove_file(&file).unwrap();
        fs::rename(moved, file).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    // A cached hit whose entire pair disappeared can fall back to a duplicate.
    fs::remove_file(first.with_extension("pack")).unwrap();
    fs::remove_file(first).unwrap();
    assert_eq!(store.read_blob(&a).unwrap().content(), b"a");
    failure(s.cogit().args(VERIFY));
    success(s.cogit().args(WRITE));
    success(s.git().args(VERIFY));
    compare(&s, &[a, b]);
}

fn seal(bytes: &mut [u8]) {
    let (body, tail) = bytes.split_at_mut(bytes.len() - 20);
    tail.copy_from_slice(&Sha1::digest(body));
}

#[test]
fn bounds_checks_and_semantic_corruption_with_recomputed_trailers() {
    let (s, repo, path) = fixture();
    let a = blob(&repo, b"a");
    let b = blob(&repo, b"b");
    pair(&repo, &[a, b]);
    strip(&repo);
    success(s.cogit().args(WRITE));
    let original = fs::read(&path).unwrap();
    let store = repo.objects();
    let reject = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        assert!(midx::verify(&repo).is_err());
        assert_eq!(store.read_blob(&a).unwrap().content(), b"a");
        assert_eq!(store.read_blob(&b).unwrap().content(), b"b");
        assert_eq!(fs::read(&path).unwrap(), bytes);
    };
    for len in [0, 7, 12, 31, 32, 71, original.len() - 1] {
        reject(&original[..len]);
    }
    // Four chunks, one name plus two padding bytes, two IDs and offsets.
    let fanout = 72 + 52;
    let ids = fanout + 1024;
    let offsets = ids + 40;
    let mut wrong_hash = original.clone();
    *wrong_hash.last_mut().unwrap() ^= 1;
    reject(&wrong_hash);
    for (pos, bad) in [
        (0, b"BAD!".as_slice()),
        (4, &[2]),
        (5, &[2]),
        (6, &[255]),
        (7, &[1]),
        (8, &[255; 4]),
        (12, b"OOFF"),
        (16, &[255; 8]),
        (28, &[0; 8]),
        (60, b"BASE"),
        (64, &[255; 8]),
        (72, b"../"),
        (121, b"x"),
        (123, b"x"),
        (fanout, &[255; 4]),
        (fanout + 1020, &[255; 4]),
        (ids, &original[ids + 20..ids + 40]),
        (offsets, &[255; 4]),
        (offsets + 4, &[0; 4]),
        (offsets + 4, &[128, 0, 0, 0]),
        (offsets + 4, &[127, 255, 255, 255]),
        (offsets + 4, &original[offsets + 12..offsets + 16]),
    ] {
        let mut data = original.clone();
        data[pos..pos + bad.len()].copy_from_slice(bad);
        seal(&mut data);
        reject(&data);
    }
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    failure(s.cogit().args(VERIFY));
    assert_eq!(store.read_blob(&a).unwrap().content(), b"a");
    reject(&wrong_hash);
    failure(s.cogit().args(["gc", "--apply"]));
    failure(s.cogit().arg("pack"));
    assert_eq!(fs::read(&path).unwrap(), wrong_hash);
    success(s.cogit().args(WRITE));
    assert_eq!(fs::read(&path).unwrap(), original);
    success(s.git().args(VERIFY));
}

#[test]
fn writer_respects_foreign_locks_links_and_sidecars() {
    let (s, repo, path) = fixture();
    let id = blob(&repo, b"old");
    pair(&repo, &[id]);
    strip(&repo);
    success(s.cogit().args(WRITE));
    let saved = fs::read(&path).unwrap();
    let lock = path.with_extension("lock");
    fs::write(&lock, b"other writer").unwrap();
    failure(s.cogit().args(WRITE));
    failure(s.cogit().arg("pack"));
    failure(s.cogit().args(["gc", "--apply"]));
    assert_eq!(fs::read(&lock).unwrap(), b"other writer");
    fs::remove_file(&lock).unwrap();
    let guard = cogit::workspace::guard(&repo, false).unwrap();
    failure(s.cogit().args(WRITE));
    drop(guard);
    let sidecar = path.with_extension("d");
    fs::create_dir(&sidecar).unwrap();
    failure(s.cogit().args(WRITE));
    fs::remove_dir(sidecar).unwrap();
    assert_eq!(fs::read(&path).unwrap(), saved);
    let mut future = saved.clone();
    future[4] = 2;
    seal(&mut future);
    fs::write(&path, &future).unwrap();
    failure(s.cogit().args(WRITE));
    assert_eq!(fs::read(&path).unwrap(), future);
    fs::write(&path, &saved).unwrap();
    let outside = s.work.join("outside");
    fs::rename(&path, &outside).unwrap();
    symlink(&outside, &path).unwrap();
    assert_eq!(repo.objects().read_blob(&id).unwrap().content(), b"old");
    failure(s.cogit().args(VERIFY));
    failure(s.cogit().args(WRITE));
    failure(s.cogit().arg("pack"));
    failure(s.cogit().args(["gc", "--apply"]));
    assert!(path.is_symlink());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&outside, &path).unwrap();
    failure(s.cogit().args(WRITE));
    assert_eq!(fs::read(&outside).unwrap(), saved);
    assert!(!lock.exists());
}

#[test]
fn repack_refreshes_and_gc_reindexes_only_the_isolated_survivors() {
    let (s, repo, path) = fixture();
    let a = blob(&repo, b"keep");
    let b = blob(&repo, b"garbage");
    let old = pair(&repo, &[a, b]);
    success(s.git().args(WRITE));
    let c = blob(&repo, b"added");
    for (id, name) in [(a, "a"), (c, "c")] {
        success(s.git().args(["tag", name, &id.to_string()]));
    }
    success(s.cogit().arg("pack"));
    assert!(old.is_file());
    strip(&repo);
    assert_eq!(midx::verify(&repo).unwrap(), 3);
    success(s.git().args(VERIFY));
    let before = fs::read(&path).unwrap();
    let store = repo.objects();
    assert_eq!(store.read_blob(&b).unwrap().content(), b"garbage");
    success(s.cogit().arg("gc"));
    assert_eq!(fs::read(&path).unwrap(), before);
    success(s.cogit().args(["gc", "--apply"]));
    assert!(!old.exists());
    assert_eq!(midx::verify(&repo).unwrap(), 2);
    assert!(store.read_blob(&b).is_err());
    assert_eq!(store.read_blob(&a).unwrap().content(), b"keep");
    success(s.git().args(VERIFY));
    compare(&s, &[a, c]);
    failure(s.git().args(["cat-file", "-p", &b.to_string()]));
}

#[test]
fn native_delta_pack_and_indirect_offsets_are_verified_before_use() {
    let (s, repo, path) = fixture();
    let data: Vec<_> = (0u32..512)
        .flat_map(|i| Sha1::digest(i.to_be_bytes()))
        .collect();
    let ids = [1, 2, 3].map(|n| {
        let mut version = data.clone();
        version[60] = n;
        blob(&repo, &version)
    });
    git_pair(&s, &ids);
    strip(&repo);
    let report = success(s.cogit().args(["verify-pack", "-v"]));
    assert!(String::from_utf8(report).unwrap().contains("chain length"));
    success(s.cogit().args(WRITE));
    success(s.git().args(VERIFY));
    compare(&s, &ids);

    // Force one small offset through LOFF. The pack cap keeps normal writes
    // direct; both readers should resolve the same physical entry either way.
    let mut bytes = fs::read(&path).unwrap();
    bytes.truncate(bytes.len() - 20);
    bytes[6] = 5;
    for pos in [16, 28, 40, 52, 64] {
        let old = u64::from_be_bytes(bytes[pos..pos + 8].try_into().unwrap());
        bytes[pos..pos + 8].copy_from_slice(&(old + 12).to_be_bytes());
    }
    bytes[60..64].copy_from_slice(b"LOFF");
    let end = (bytes.len() + 12 + 8) as u64;
    bytes.splice(72..72, [0; 4].into_iter().chain(end.to_be_bytes()));
    let pos = bytes.len() - 4;
    let offset = u32::from_be_bytes(bytes[pos..].try_into().unwrap());
    bytes[pos..].copy_from_slice(&0x8000_0000u32.to_be_bytes());
    bytes.extend(u64::from(offset).to_be_bytes());
    bytes.extend(Sha1::digest(&bytes));
    fs::write(&path, &bytes).unwrap();
    success(s.git().args(VERIFY));
    success(s.cogit().args(VERIFY));
    compare(&s, &ids);
    for bad in [0u64, u64::MAX, 1 << 32] {
        bytes[pos + 4..pos + 12].copy_from_slice(&bad.to_be_bytes());
        seal(&mut bytes);
        fs::write(&path, &bytes).unwrap();
        assert!(midx::verify(&repo).is_err());
        assert_eq!(repo.objects().read_blob(&ids[0]).unwrap().content()[60], 1);
    }
}

#[test]
fn gc_never_silently_drops_an_existing_index_for_an_empty_store() {
    let (s, repo, path) = fixture();
    let id = blob(&repo, b"unreferenced");
    pair(&repo, &[id]);
    strip(&repo);
    success(s.cogit().args(WRITE));
    let prior = fs::read(&path).unwrap();
    success(s.cogit().arg("gc"));
    failure(s.cogit().args(["gc", "--apply"]));
    assert_eq!(fs::read(&path).unwrap(), prior);
    success(s.git().args(VERIFY));
    compare(&s, &[id]);
}
