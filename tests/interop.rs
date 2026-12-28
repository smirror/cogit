//! Dynamic loose-object fixtures, no external repositories or user config.
mod common;
use common::{failure, success, Sandbox};
use std::fs;

fn native_fixture() -> Sandbox {
    let s = Sandbox::new();
    success(s.git_raw().args([
        "init",
        "--initial-branch=main",
        "--object-format=sha1",
        "--separate-git-dir=.cogit",
        ".",
    ]));
    fs::write(s.work.join(".cogit/info/exclude"), b"/.cogit/\n").unwrap();
    for (key, value) in [
        ("core.autocrlf", "false"),
        ("core.filemode", "true"),
        ("index.version", "2"),
        ("gc.auto", "0"),
    ] {
        success(s.git().args(["config", key, value]));
    }
    fs::write(s.work.join("seed"), b"native\n").unwrap();
    success(s.git().args(["add", "seed"]));
    success(s.git().args(["commit", "-m", "native root"]));
    assert_eq!(
        &fs::read(s.work.join(".cogit/index")).unwrap()[..8],
        b"DIRC\0\0\0\x02"
    );
    s
}

#[test]
fn native_and_cogit_alternate_index_commits_switch_restore_and_merge() {
    let s = native_fixture();
    let w = &s.work;
    let git_pointer = fs::read(w.join(".git")).unwrap();
    assert!(success(s.cogit().arg("status")).is_empty());
    success(s.cogit().args(["branch", "topic"]));
    success(s.cogit().args(["switch", "topic"]));
    fs::write(w.join("seed"), b"changed\n").unwrap();
    success(s.cogit().args(["add", "seed"]));
    success(s.cogit().args(["save", "-m", "stage"]));
    success(s.git().args(["switch", "main"]));
    success(s.cogit().args(["merge", "topic"]));
    assert_eq!(fs::read(w.join("seed")).unwrap(), b"changed\n");
    fs::remove_file(w.join("seed")).unwrap();
    success(s.cogit().args(["restore", "seed"]));
    fs::write(w.join("ours"), b"\xff\x00").unwrap();
    success(s.cogit().args(["add", "-A"]));
    success(s.git().args(["commit", "-m", "git reads cogit index"]));
    success(s.cogit().args(["switch", "topic"]));
    fs::write(w.join("theirs"), b"").unwrap();
    success(s.git().args(["rm", "seed"]));
    success(s.git().args(["add", "theirs"]));
    success(s.cogit().args(["commit", "-m", "cogit reads git index"]));
    success(s.cogit().args(["switch", "main"]));
    success(s.cogit().args(["merge", "topic"]));
    assert_eq!(
        success(s.git().args(["ls-tree", "-r", "--name-only", "HEAD"])),
        b"ours\ntheirs\n"
    );
    assert_eq!(success(s.git().args(["show", "HEAD:ours"])), b"\xff\0");
    assert_eq!(
        success(s.git().args(["ls-files", "--stage", "-z"])),
        success(s.cogit().args(["ls-files", "--stage", "-z"]))
    );
    assert_eq!(
        success(s.git().args(["rev-list", "--count", "HEAD"])),
        b"5\n"
    );
    assert!(success(s.git().args(["status", "--porcelain"])).is_empty());
    assert!(success(s.cogit().arg("st")).is_empty());
    success(s.git().args(["fsck", "--full", "--strict"]));
    assert_eq!(fs::read(w.join(".git")).unwrap(), git_pointer);
}

#[test]
fn informational_dangling_blob_is_distinct_from_missing_reachable_data() {
    let s = native_fixture();
    fs::write(s.work.join("untracked"), b"unused").unwrap();
    let dangling = success(s.cogit().args(["hash", "-w", "untracked"]));
    let fsck = success(s.git().args(["fsck", "--full", "--no-reflogs"]));
    assert!(String::from_utf8(fsck).unwrap().contains(&format!(
        "dangling blob {}",
        std::str::from_utf8(&dangling).unwrap().trim()
    )));
    let oid = success(s.git().args(["rev-parse", "HEAD:seed"]));
    let hex = std::str::from_utf8(&oid).unwrap().trim();
    let object = s
        .work
        .join(".cogit/objects")
        .join(&hex[..2])
        .join(&hex[2..]);
    fs::remove_file(object).unwrap();
    let result = s.git().args(["fsck", "--full"]).output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("missing blob"));
    failure(s.cogit().arg("status"));
    failure(s.cogit().arg("write-tree"));
    assert_eq!(fs::read(s.work.join("seed")).unwrap(), b"native\n");
}
