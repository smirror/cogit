mod common;
use common::{failure, success, Sandbox};
use sha1::{Digest, Sha1};
use std::fs::{self, File, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

fn seeded() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for (name, text) in [("a/key", "old"), ("sub/key", "two")] {
        let path = s.work.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    success(s.cogit().args(["track", "."]));
    success(s.cogit().args(["save", "base"]));
    s
}
fn stats(s: &Sandbox) -> String {
    String::from_utf8(success(s.cogit().args(["update-index", "--stats"]))).unwrap()
}
fn tree(s: &Sandbox, expected: &str) -> Vec<u8> {
    let out = s.cogit().args(["write-tree", "--stats"]).output().unwrap();
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stderr).contains(expected),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}
#[test]
fn stat_hints_are_not_content_or_permission_authority() {
    let s = seeded();
    let a = s.work.join("a/key");
    let index = s.work.join(".cogit/index");
    let mtime = a.metadata().unwrap().modified().unwrap();
    assert!(stats(&s).contains("reads=2 bytes=6"));
    success(s.cogit().args(["update-index", "--refresh"]));
    // Force the index into the racy window, then past it without sleeping.
    File::open(&index).unwrap().set_modified(mtime).unwrap();
    assert!(stats(&s).contains("reads=2"));
    File::open(&index)
        .unwrap()
        .set_modified(mtime + Duration::from_secs(20))
        .unwrap();
    let warmed = stats(&s);
    assert!(warmed.contains("hits=2"), "{warmed}");
    assert!(success(s.git().args(["diff-files", "--name-only"])).is_empty());
    fs::write(&a, b"new").unwrap();
    File::open(&a).unwrap().set_modified(mtime).unwrap();
    assert_eq!(success(s.cogit().arg("status")), b" M a/key\n");
    let before = fs::read(&index).unwrap();
    failure(s.cogit().args(["update-index", "--refresh"]));
    assert_eq!(fs::read(&index).unwrap(), before);
    fs::write(&a, b"old").unwrap();
    fs::set_permissions(&a, Permissions::from_mode(0o755)).unwrap();
    assert_eq!(success(s.cogit().arg("status")), b" M a/key\n");
    success(s.git().args(["add", "a/key"]));
    assert_eq!(success(s.cogit().arg("status")), b"M  a/key\n");
}
#[test]
fn cache_tree_roundtrip_invalidate_only_ancestors_and_verify_unrelated_blobs() {
    let s = seeded();
    let index = s.work.join(".cogit/index");
    let before = tree(&s, "verified=2 reused=0 rebuilt=3");
    assert_eq!(before, success(s.git().arg("write-tree")));
    let bytes = fs::read(&index).unwrap();
    assert!(bytes.windows(4).any(|p| p == b"TREE"));
    assert_eq!(tree(&s, "verified=2 reused=3 rebuilt=0"), before);
    assert_eq!(fs::read(&index).unwrap(), bytes);
    fs::write(s.work.join("a/key"), b"edit").unwrap();
    success(s.cogit().args(["pick", "a/key"]));
    let next = tree(&s, "verified=2 reused=1 rebuilt=2");
    assert_ne!(next, before);
    assert_eq!(next, success(s.git().arg("write-tree")));
    // Have native Git generate a fresh TREE, not just echo our root.
    fs::write(s.work.join("a/key"), b"git").unwrap();
    success(s.git().args(["add", "a/key"]));
    let native = success(s.git().arg("write-tree"));
    assert_eq!(native, tree(&s, "verified=2 reused=3 rebuilt=0"));
    let blob = String::from_utf8(success(s.git().args(["rev-parse", ":sub/key"]))).unwrap();
    let blob = blob.trim();
    let backup = fs::read(&index).unwrap();
    fs::write(
        s.work
            .join(".cogit/objects")
            .join(&blob[..2])
            .join(&blob[2..]),
        b"bad",
    )
    .unwrap();
    failure(s.cogit().arg("write-tree"));
    assert_eq!(fs::read(index).unwrap(), backup);
}
#[test]
fn stale_or_malformed_optional_tree_cannot_lie_about_the_root() {
    let s = seeded();
    let index = s.work.join(".cogit/index");
    let tree_id = tree(&s, "rebuilt=3");
    let other = String::from_utf8(success(s.git().args(["rev-parse", "HEAD:a"]))).unwrap();
    for malformed in [false, true] {
        let mut data = fs::read(&index).unwrap();
        data.truncate(data.len() - 20);
        let root = hex::decode(std::str::from_utf8(&tree_id).unwrap().trim()).unwrap();
        let at = data.windows(20).position(|x| x == root).unwrap();
        if malformed {
            data[at - 1] = b'x';
        } else {
            data[at..at + 20].copy_from_slice(&hex::decode(other.trim()).unwrap());
        }
        data.extend(Sha1::digest(&data));
        fs::write(&index, data).unwrap();
        assert_eq!(
            tree(&s, if malformed { "rebuilt=3" } else { "rebuilt=1" }),
            tree_id
        );
    }
}
