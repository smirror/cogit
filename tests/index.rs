mod common;
use cogit::index::{self, IndexLock, Snapshot, Tracked};
use cogit::object::{tree::Mode, ObjectId};
use cogit::repository::Repository;
use common::{success, Sandbox};
use sha1::{Digest, Sha1};
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn index_v2_matches_git_in_both_directions() {
    let s = Sandbox::new();
    let (repo, _) = Repository::init(&s.work).unwrap();
    fs::create_dir(s.work.join("dir")).unwrap();
    for name in ["dir/日本語", "dir.c", "ab", "tab\tname", "run"] {
        fs::write(s.work.join(name), name).unwrap();
    }
    fs::set_permissions(s.work.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
    success(s.git().env("GIT_INDEX_VERSION", "2").args([
        "add",
        "--",
        "dir",
        "dir.c",
        "ab",
        "tab\tname",
        "run",
    ]));
    success(s.git().arg("write-tree")); // includes an optional TREE extension
    let original = index::read(&repo).unwrap();
    assert_eq!(original.len(), 5);
    let expected = success(s.git().args(["ls-files", "--stage", "-z"]));
    assert_eq!(
        success(s.cogit().args(["ls-files", "--stage", "-z"])),
        expected
    );
    assert_eq!(
        success(s.cogit().arg("ls-files")),
        success(s.git().arg("ls-files"))
    );
    let lock = IndexLock::acquire(&repo).unwrap();
    assert!(IndexLock::acquire(&repo).is_err());
    lock.publish(&original, &original).unwrap();
    assert_eq!(
        success(s.git().args(["ls-files", "--stage", "-z"])),
        expected
    );
    let path = repo.git_dir().join("index");
    let before = fs::read(&path).unwrap();
    assert!(IndexLock::acquire(&repo)
        .unwrap()
        .publish(&Snapshot::new(), &Snapshot::new())
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!repo.git_dir().join("index.lock").exists());
}

#[test]
fn malformed_and_unsupported_index_entries_are_not_accepted() {
    let file = Tracked {
        mode: Mode::File,
        intent: false,
        id: ObjectId::from_bytes([1; 20]),
    };
    let entries = Snapshot::from([(b"ab".to_vec(), file), (b"cd".to_vec(), file)]);
    let raw = index::encode(&entries).unwrap();
    assert_eq!(index::decode(&raw).unwrap(), entries);
    for n in 0..raw.len() {
        assert!(index::decode(&raw[..n]).is_err());
    }
    let mut corrupt = raw.clone();
    corrupt[12] ^= 1;
    assert!(index::decode(&corrupt).is_err());
    let seal = |mut data: Vec<u8>| {
        data.extend(Sha1::digest(&data));
        data
    };
    for (i, b) in [
        (7, 3),
        (7, 5), // unsupported version with a valid trailer
        (11, 3),
        (12 + 60, 16),
        (12 + 60, 64),
        (12 + 61, 1),
        (12 + 65, 1),
        (12 + 62, b'z'),
        (12 + 26, 0),
    ] {
        let mut data = raw[..raw.len() - 20].to_vec();
        data[i] = b;
        assert!(index::decode(&seal(data)).is_err(), "{i}");
    }
    for ext in [b"link\0\0\0\0", b"TREE\0\0\0\x01", b"abcd\0\0\0\0"] {
        let mut data = raw[..raw.len() - 20].to_vec();
        data.extend(ext);
        assert!(index::decode(&seal(data)).is_err());
    }
    for name in [
        ".git/x", ".CoGit/a", "../out", "/x", "x//y", "x/./y", "x/", "a\0b",
    ] {
        assert!(index::encode(&Snapshot::from([(name.as_bytes().to_vec(), file)])).is_err());
    }
    let long = Snapshot::from([(vec![b'a'; 4100], file)]);
    assert_eq!(index::decode(&index::encode(&long).unwrap()).unwrap(), long);
}
