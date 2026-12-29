mod common;
use cogit::index::{self, IndexLock, Snapshot, Stages, Tracked};
use cogit::object::{
    blob::Blob,
    tree::Mode,
    HashKind::{Sha1, Sha256},
};
use cogit::repository::Repository;
use common::{success, Sandbox};
use std::fs;
use std::time::{Duration, SystemTime};

fn fixture() -> (Sandbox, Repository) {
    let s = Sandbox::new();
    let (repo, _) = Repository::init_with_formats(&s.work, None, Some(Sha256)).unwrap();
    for name in ["hide/a", "keep/b"] {
        let path = s.work.join(name);
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(path, name).unwrap();
    }
    success(s.git().args(["add", "hide/a", "keep/b"]));
    (s, repo)
}

#[test]
fn standalone_snapshots_bind_even_empty_indexes_to_the_requested_format() {
    let empty = Blob::new(Vec::new());
    for (hash, other) in [(Sha1, Sha256), (Sha256, Sha1)] {
        let mut entries = Snapshot::new();
        let bytes = index::encode_for(hash, &entries).unwrap();
        assert_eq!(bytes.len(), 12 + hash.len());
        assert_eq!(index::decode_for(hash, &bytes).unwrap(), entries);
        assert!(index::decode_for(other, &bytes).is_err());
        let intent = Tracked {
            mode: Mode::File,
            intent: true,
            id: empty.object_id_for(hash),
        };
        entries.insert(b"a".to_vec(), intent);
        let bytes = index::encode_for(hash, &entries).unwrap();
        assert_eq!(bytes[7], 3);
        assert_eq!(index::decode_for(hash, &bytes).unwrap(), entries);
        assert!(index::encode_for(other, &entries).is_err());
        assert!(index::decode_for(other, &bytes).is_err());
        for (id, pending) in [
            (empty.object_id_for(other), true),
            (other.digest(b"x"), false),
            (hash.zero(), false),
            (hash.digest(b"x"), true),
        ] {
            entries.insert(
                b"b".to_vec(),
                Tracked {
                    id,
                    intent: pending,
                    ..intent
                },
            );
            assert!(index::validate(&entries).is_err());
            assert!(index::encode_for(hash, &entries).is_err());
        }
        // Give each truncated entry a valid outer checksum to reach the record parser.
        for n in 12..bytes.len() - hash.len() {
            let mut bad = bytes[..n].to_vec();
            bad.extend(hash.digest(&bad).as_bytes());
            assert!(index::decode_for(hash, &bad).is_err());
        }
    }
}

#[test]
fn native_tree_reuse_partial_invalidation_and_refresh_receipt() {
    let (s, repo) = fixture();
    let native = success(s.git().arg("write-tree"));
    let (root, stats) = index::write_tree(&repo).unwrap();
    assert_eq!(native, format!("{root}\n").as_bytes());
    assert_eq!(stats.reused, 3);
    let path = repo.git_dir().join("index");
    index::refresh(&repo).unwrap();
    let bytes = fs::read(&path).unwrap();
    let receipt = repo.git_dir().join("index-stat.checksum");
    let sum = &bytes[bytes.len() - 32..];
    assert_eq!(fs::read(&receipt).unwrap(), sum);
    fs::File::open(&path)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(20))
        .unwrap();
    let entries = index::read(&repo).unwrap();
    let paths = entries.keys().cloned().collect();
    let stats = || index::scan(&repo, &entries, &paths).unwrap().1;
    assert_eq!(stats().hits, 2);
    fs::write(receipt, &sum[12..]).unwrap();
    assert_eq!(stats().reads, 2);

    index::set_version(&repo, 4).unwrap();
    let mut changed = entries.clone();
    changed.get_mut(b"keep/b".as_slice()).unwrap().id = entries[b"hide/a".as_slice()].id;
    IndexLock::acquire(&repo)
        .unwrap()
        .publish(&entries, &changed)
        .unwrap();
    let (tree, stats) = index::write_tree(&repo).unwrap();
    assert_eq!((stats.reused, stats.rebuilt), (1, 2));
    assert_ne!(tree, root);
    assert_eq!(
        success(s.git().arg("write-tree")),
        format!("{tree}\n").as_bytes()
    );
    assert_eq!(index::version(&repo).unwrap(), 4);
}

#[test]
fn split_overlays_and_repeated_stages_cannot_publish_mixed_ids() {
    let (s, repo) = fixture();
    fs::write(s.work.join("new"), b"pending").unwrap();
    success(s.git().args(["add", "-N", "new"]));
    assert_eq!(index::version(&repo).unwrap(), 3);
    success(s.git().args(["update-index", "--index-version=4"]));
    success(s.git().args(["update-index", "--split-index"]));
    let entries = index::read(&repo).unwrap();
    assert!(entries[b"new".as_slice()].intent);
    let args = ["ls-files", "-sz"];
    assert_eq!(
        index::listing(&entries, true, true).unwrap(),
        success(s.git().args(args))
    );
    index::set_split(&repo, true).unwrap();
    let path = repo.git_dir().join("index");
    let split = fs::read(&path).unwrap();
    assert_eq!(&split[12..16], b"link");
    let base_id = &split[20..52];
    let base = repo
        .git_dir()
        .join(format!("sharedindex.{}", hex::encode(base_id)));
    let shared = fs::read(&base).unwrap();
    assert!(shared.ends_with(base_id));
    let mut mixed = entries.clone();
    let first = *entries.values().next().unwrap();
    let foreign = Tracked {
        id: Sha1.digest(b"x"),
        ..first
    };
    mixed.insert(b"other".to_vec(), foreign);
    assert!(IndexLock::acquire(&repo)
        .unwrap()
        .publish(&entries, &mixed)
        .is_err());
    let old = index::read_stages(&repo).unwrap();
    let mut stages = Stages::from([((b"p".to_vec(), 1), first), ((b"p".to_vec(), 2), foreign)]);
    assert!(index::list_stages(&stages, true, true).is_err());
    assert!(index::replace_stages(&repo, &old, &stages).is_err());
    assert_eq!(fs::read(&path).unwrap(), split);
    stages.insert((b"p".to_vec(), 2), first);
    index::replace_stages(&repo, &old, &stages).unwrap();
    assert_eq!(
        index::list_stages(&stages, true, true).unwrap(),
        success(s.git().args(args))
    );
    assert_eq!(index::read_stages(&repo).unwrap(), stages);
    assert_eq!(fs::read(&base).unwrap(), shared);
    fs::write(&base, index::encode(&Snapshot::new()).unwrap()).unwrap();
    assert!(index::read_stages(&repo).is_err());
    assert!(!path.with_extension("lock").exists());
}

#[test]
fn sparse_directory_and_recovery_require_full_sha256_checksums() {
    let (s, repo) = fixture();
    success(s.cogit().args(["save", "base"]));
    let full = index::read(&repo).unwrap();
    let path = repo.git_dir().join("index");
    let before = fs::read(&path).unwrap();
    success(
        s.cogit()
            .args(["sparse-checkout", "set", "--sparse-index", "keep"]),
    );
    let sparse = fs::read(&path).unwrap();
    assert_eq!(index::read(&repo).unwrap(), full);
    let tree = success(s.git().args(["rev-parse", "HEAD:hide"]));
    assert_eq!(hex::encode(&sparse[52..84]).as_bytes(), &tree[..64]);
    assert!(!s.work.join("hide/a").exists());
    let journal = repo.git_dir().join("sparse-transition");
    let plan = |old: &[u8]| {
        let json = serde_json::json!({
            "before": hex::encode(old),
            "after": hex::encode(&sparse[sparse.len() - 32..]),
            "hidden": [b"hide/a"],
        });
        let mut data = serde_json::to_vec(&json).unwrap();
        data.extend(Sha256.digest(&data).as_bytes());
        data
    };
    fs::write(&journal, plan(&before[before.len() - 20..])).unwrap();
    assert!(cogit::workspace::recover(&repo).is_err());
    assert!(journal.exists());
    fs::write(&journal, plan(&before[before.len() - 32..])).unwrap();
    cogit::workspace::recover(&repo).unwrap();
    assert!(!journal.exists());
    success(s.cogit().args(["sparse-checkout", "disable"]));
    assert_eq!(fs::read(s.work.join("hide/a")).unwrap(), b"hide/a");
}
