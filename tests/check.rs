mod common;
use common::{success, Sandbox};
use std::fs;

fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    success(s.cogit().args(["check", "--full"]));
    fs::write(s.work.join("a"), "saved").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "root"]));
    s
}
fn object(s: &Sandbox, id: &str) -> std::path::PathBuf {
    s.work.join(".cogit/objects").join(&id[..2]).join(&id[2..])
}
fn rejects(s: &Sandbox, args: &[&str], reason: &str) {
    let out = s.cogit().args(args).output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(reason) && !err.contains("panicked"), "{err}");
}
#[test]
fn full_distinguishes_unreferenced_from_corruption_without_repairs() {
    let s = setup();
    fs::write(s.work.join("loose"), "orphan").unwrap();
    let id = String::from_utf8(success(s.cogit().args(["hash", "-w", "loose"]))).unwrap();
    let id = id.trim();
    let before = fs::read(s.work.join(".cogit/index")).unwrap();
    let git = String::from_utf8(success(s.git().args(["fsck", "--full"]))).unwrap();
    assert!(git.contains(&format!("dangling blob {id}")));
    let out = String::from_utf8(success(s.cogit().args(["check", "--full"]))).unwrap();
    assert!(out.contains(&format!("unreferenced blob {id}")));
    let path = object(&s, id);
    fs::write(&path, "broken").unwrap();
    success(s.cogit().arg("check"));
    rejects(&s, &["check", "--full"], "corrupt");
    let out = s.git().args(["fsck", "--full"]).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains(id));
    assert_eq!(fs::read(&path).unwrap(), b"broken");
    assert_eq!(fs::read(s.work.join(".cogit/index")).unwrap(), before);
}
#[test]
fn checks_ancestors_and_index_only_blobs() {
    let s = setup();
    let id = String::from_utf8(success(s.git().args(["rev-parse", "HEAD:a"]))).unwrap();
    fs::write(s.work.join("a"), "new").unwrap();
    success(s.cogit().args(["save", "next"]));
    let path = object(&s, id.trim());
    fs::remove_file(&path).unwrap();
    rejects(&s, &["check"], "missing object");
    let out = s.git().args(["fsck", "--full"]).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stdout).contains(id.trim()));
    assert!(!path.exists());
    let s = setup();
    fs::write(s.work.join("a"), "picked").unwrap();
    success(s.cogit().args(["pick", "a"]));
    let id = String::from_utf8(success(s.git().args(["rev-parse", ":a"]))).unwrap();
    fs::write(object(&s, id.trim()), "invalid").unwrap();
    rejects(&s, &["check"], "corrupt");
}
#[test]
fn checks_noncurrent_refs_head_types_and_index_checksum() {
    let s = setup();
    let dir = s.work.join(".cogit");
    let blob = success(s.git().args(["rev-parse", "HEAD:a"]));
    let other = dir.join("refs/heads/other");
    fs::write(&other, blob).unwrap();
    rejects(&s, &["check"], "expected commit");
    fs::remove_file(other).unwrap();
    let mut bytes = fs::read(dir.join("index")).unwrap();
    bytes[15] ^= 1;
    fs::write(dir.join("index"), bytes).unwrap();
    rejects(&s, &["check"], "checksum");
    fs::write(dir.join("HEAD"), "bad").unwrap();
    rejects(&s, &["check"], "HEAD");
}
