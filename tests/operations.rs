mod common;
use common::{failure, success, Sandbox};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("a"), "initial").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "first"]));
    s
}
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            result.extend(files(&p));
        } else {
            result.insert(p.clone(), fs::read(p).unwrap());
        }
    }
    result
}
#[test]
fn preview_and_persistent_history_leave_edits_alone() {
    let s = setup();
    let w = &s.work;
    let head = success(s.git().args(["rev-parse", "HEAD"]));
    fs::write(w.join("a"), "later").unwrap();
    fs::write(w.join("private"), "secret").unwrap();
    let before = files(w);
    let preview = success(s.cogit().args(["undo", "--preview"]));
    assert!(preview.starts_with(b"undo save\n"));
    assert_eq!(before, files(w));
    assert_eq!(success(s.cogit().arg("undo")), preview);
    assert!(!w.join(".cogit/refs/heads/main").exists());
    assert_eq!(success(s.git().arg("ls-files")), b"a\n");
    success(s.cogit().arg("undo"));
    assert!(success(s.git().arg("ls-files")).is_empty());
    failure(s.cogit().arg("undo"));
    success(s.cogit().arg("redo"));
    success(s.cogit().arg("redo"));
    assert_eq!(success(s.git().args(["rev-parse", "HEAD"])), head);
    success(s.cogit().args(["forget", "a"]));
    success(s.cogit().arg("undo"));
    assert_eq!(success(s.git().arg("ls-files")), b"a\n");
    failure(s.cogit().args(["mv", "a", "private"]));
    success(s.cogit().arg("redo"));
    success(s.cogit().arg("undo"));
    success(s.cogit().args(["save", "second"]));
    failure(s.cogit().arg("redo"));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"later");
    assert_eq!(fs::read(w.join("private")).unwrap(), b"secret");
    assert_eq!(
        success(s.git().args(["rev-list", "--count", "HEAD"])),
        b"2\n"
    );
}
#[test]
fn replay_checks_every_file_before_removing_any() {
    let s = setup();
    let w = &s.work;
    fs::write(w.join("a"), "dirty").unwrap();
    success(s.cogit().args(["mv", "a", "b"]));
    fs::write(w.join("a"), "untracked").unwrap();
    let before = files(w);
    failure(s.cogit().arg("undo"));
    assert_eq!(before, files(w));
    fs::rename(w.join("a"), w.join("keep")).unwrap();
    fs::write(w.join("b"), "edited").unwrap();
    failure(s.cogit().arg("undo"));
    assert_eq!(fs::read(w.join("b")).unwrap(), b"edited");
    fs::write(w.join("b"), "dirty").unwrap();
    success(s.cogit().arg("undo"));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"dirty");
    success(s.cogit().arg("redo"));
    assert_eq!(fs::read(w.join("b")).unwrap(), b"dirty");
    success(s.cogit().arg("undo"));
    let id = String::from_utf8(success(s.cogit().args(["hash", "a"]))).unwrap();
    success(s.cogit().args(["restore", "a", "--expect", id.trim()]));
    success(s.cogit().arg("undo"));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"dirty");
    success(s.cogit().arg("redo"));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"initial");
    assert_eq!(fs::read(w.join("keep")).unwrap(), b"untracked");
}
#[test]
fn refs_switch_and_external_changes() {
    let s = setup();
    let w = &s.work;
    success(s.cogit().args(["switch", "new"]));
    success(s.cogit().arg("undo"));
    assert_eq!(success(s.cogit().arg("branch")), b"* main\n");
    success(s.cogit().arg("redo"));
    success(s.cogit().args(["branch", "-m", "new", "other"]));
    success(s.cogit().arg("undo"));
    assert_eq!(
        success(s.git().args(["symbolic-ref", "HEAD"])),
        b"refs/heads/new\n"
    );
    success(s.cogit().arg("redo"));
    fs::write(w.join("a"), "version two").unwrap();
    success(s.cogit().args(["save", "second"]));
    success(s.cogit().args(["switch", "main"]));
    success(s.cogit().arg("undo"));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"version two");
    success(s.cogit().arg("redo"));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"initial");
    success(s.cogit().args(["branch", "side"]));
    success(s.git().args(["update-ref", "refs/heads/side", "other"]));
    let before = files(w);
    failure(s.cogit().arg("undo"));
    assert_eq!(before, files(w));
}
#[test]
fn malformed_or_interrupted_history_blocks_writes() {
    let s = setup();
    let w = &s.work;
    for name in ["worktree-recovery", "index.lock", "HEAD.lock", "operations"] {
        let path = w.join(".cogit").join(name);
        fs::write(&path, "busy").unwrap();
        let before = files(w);
        failure(s.cogit().arg("undo"));
        assert_eq!(before, files(w));
        if name == "operations" {
            failure(s.cogit().args(["forget", "a"]));
            assert_eq!(before, files(w));
        } else {
            fs::remove_file(&path).unwrap();
        }
    }
}
