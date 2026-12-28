mod common;
use common::{failure, success, success_with_input, Sandbox};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

fn setup() -> Sandbox {
    let s = Sandbox::new();
    let w = &s.work;
    success(s.cogit().arg("init"));
    fs::write(w.join("a"), b"main\n").unwrap();
    success(s.cogit().args(["add", "a"]));
    success(s.cogit().args(["commit", "-m", "main"]));
    success(s.cogit().args(["branch", "topic/x"]));
    assert_eq!(success(s.cogit().arg("branch")), b"* main\n  topic/x\n");
    failure(s.cogit().args(["branch", "topic/x"]));
    success(s.cogit().args(["switch", "topic/x"]));
    fs::write(w.join("a"), b"topic\n").unwrap();
    fs::create_dir(w.join("dir")).unwrap();
    fs::write(w.join("dir/b"), b"\xff\0").unwrap();
    fs::set_permissions(w.join("dir/b"), fs::Permissions::from_mode(0o755)).unwrap();
    success(s.cogit().args(["add", "-A"]));
    success(s.cogit().args(["save", "-m", "feature"]));
    success(s.cogit().args(["switch", "main"]));
    s
}
fn state(s: &Sandbox) -> Vec<Vec<u8>> {
    [
        "a",
        ".cogit/index",
        ".cogit/HEAD",
        ".cogit/refs/heads/main",
        ".cogit/refs/heads/topic/x",
    ]
    .iter()
    .map(|p| fs::read(s.work.join(p)).unwrap())
    .collect()
}

#[test]
fn switch_roundtrip_and_guarded_index_restore() {
    let s = setup();
    let w = &s.work;
    fs::write(w.join("notes"), b"keep").unwrap();
    for name in ["topic/x", "main", "topic/x"] {
        success(s.cogit().args(["switch", name]));
        assert_eq!(
            success(s.git().args(["symbolic-ref", "--short", "HEAD"])),
            format!("{name}\n").as_bytes()
        );
        assert_eq!(
            fs::read(w.join("a")).unwrap(),
            success(s.git().args(["show", "HEAD:a"]))
        );
        assert_eq!(
            success(s.git().arg("write-tree")),
            success(s.git().args(["rev-parse", "HEAD^{tree}"]))
        );
        if name == "main" {
            assert!(!w.join("dir/b").exists());
        } else {
            assert_eq!(fs::read(w.join("dir/b")).unwrap(), b"\xff\0");
            assert_ne!(
                fs::metadata(w.join("dir/b")).unwrap().permissions().mode() & 0o100,
                0
            );
        }
    }
    fs::write(w.join("a"), b"staged").unwrap();
    success(s.cogit().args(["add", "a"]));
    fs::remove_file(w.join("a")).unwrap();
    success(s.cogit().args(["restore", "a"]));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"staged");
    fs::write(w.join("a"), b"edited").unwrap();
    failure(s.cogit().args(["restore", "a"]));
    failure(
        s.cogit()
            .args(["restore", "--expect", &"0".repeat(40), "a"]),
    );
    assert_eq!(fs::read(w.join("a")).unwrap(), b"edited");
    let id = success(s.cogit().args(["hash", "a"]));
    let id = std::str::from_utf8(&id).unwrap().trim();
    success(s.cogit().args(["restore", "--expect", id, "a"]));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"staged");
    assert_eq!(success(s.cogit().args(["cat", "-p", id])), b"edited");
    failure(s.cogit().args(["restore", "notes"]));
    assert_eq!(fs::read(w.join("notes")).unwrap(), b"keep");
}

#[test]
fn dirty_untracked_symlink_and_locked_switch_change_nothing() {
    let s = setup();
    let w = &s.work;
    let reject = || {
        let before = state(&s);
        failure(s.cogit().args(["switch", "topic/x"]));
        assert_eq!(state(&s), before);
        assert!(!w.join(".cogit/worktree-recovery").exists());
    };
    fs::write(w.join("a"), b"dirty").unwrap();
    reject();
    success(s.cogit().args(["add", "a"]));
    reject();
    fs::write(w.join("a"), b"main\n").unwrap();
    success(s.cogit().args(["add", "a"]));
    fs::write(w.join("dir/b"), b"untracked").unwrap();
    reject();
    assert_eq!(fs::read(w.join("dir/b")).unwrap(), b"untracked");
    fs::remove_file(w.join("dir/b")).unwrap();
    fs::remove_dir(w.join("dir")).unwrap();
    symlink(w.join(".cogit"), w.join("dir")).unwrap();
    reject();
    assert!(!w.join(".cogit/b").exists());
    fs::remove_file(w.join("dir")).unwrap();
    fs::write(w.join(".cogit/refs/heads/topic/x.lock"), b"other").unwrap();
    reject();
}

#[test]
fn unsafe_native_tree_does_not_escape_or_start_a_checkout() {
    let s = setup();
    let before = state(&s);
    let blob = success(s.git().args(["rev-parse", "HEAD:a"]));
    for name in [
        "../escape",
        ".cogit",
        ".git",
        "/absolute",
        ".co\u{200d}git",
        ".Gi\u{feff}T",
    ] {
        let mut bytes = format!("100644 {name}\0").into_bytes();
        bytes.extend(hex::decode(&blob[..40]).unwrap());
        let tree = success_with_input(
            s.git()
                .args(["hash-object", "-w", "--literally", "-t", "tree", "--stdin"]),
            &bytes,
        );
        let tree = std::str::from_utf8(&tree).unwrap().trim();
        let id = success(s.git().args(["commit-tree", tree, "-m", "invalid"]));
        fs::write(s.work.join(".cogit/refs/heads/bad"), id).unwrap();
        failure(s.cogit().args(["switch", "bad"]));
        assert_eq!(before, state(&s));
        assert!(!s.work.parent().unwrap().join("escape").exists());
    }
}
