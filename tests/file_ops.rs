mod common;
use common::{failure, success, Sandbox};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let a = s.work.join("a");
    fs::write(&a, b"initial\0").unwrap();
    fs::set_permissions(&a, fs::Permissions::from_mode(0o755)).unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "root"]));
    success(s.cogit().args(["branch", "initial"]));
    s
}

#[test]
fn move_and_restore_history_preserve_mode_bytes_and_tracking() {
    let s = setup();
    let w = &s.work;
    fs::write(w.join("a"), b"local\xff").unwrap();
    success(s.cogit().args(["mv", "a", "sub/b"]));
    assert!(!w.join("a").exists());
    assert_eq!(fs::read(w.join("sub/b")).unwrap(), b"local\xff");
    assert_eq!(success(s.git().arg("ls-files")), b"sub/b\n");
    success(s.cogit().args(["save", "move"]));
    assert_eq!(success(s.git().args(["show", "HEAD:sub/b"])), b"local\xff");
    assert!(success(s.git().args(["ls-tree", "-r", "HEAD"])).starts_with(b"100755"));
    success(s.cogit().args(["restore", "a", "--from", "initial"]));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"initial\0");
    assert_ne!(
        fs::metadata(w.join("a")).unwrap().permissions().mode() & 0o100,
        0
    );
    success(s.cogit().args(["save", "bring back"]));
    success(s.git().args(["fsck", "--strict"]));
}

#[test]
fn restore_requires_exact_approval_only_for_edits() {
    let s = setup();
    let a = s.work.join("a");
    fs::write(&a, "later").unwrap();
    fs::set_permissions(&a, fs::Permissions::from_mode(0o644)).unwrap();
    success(s.cogit().args(["save", "later"]));
    success(s.cogit().args(["restore", "--from", "initial", "a"]));
    assert_eq!(fs::read(&a).unwrap(), b"initial\0");
    assert_ne!(fs::metadata(&a).unwrap().permissions().mode() & 0o100, 0);
    fs::write(&a, "private").unwrap();
    let id = String::from_utf8(success(s.cogit().args(["hash", "a"]))).unwrap();
    failure(s.cogit().args(["restore", "--from", "initial", "a"]));
    failure(s.cogit().args([
        "restore",
        "--from",
        "initial",
        "a",
        "--expect",
        &"0".repeat(40),
    ]));
    assert_eq!(fs::read(&a).unwrap(), b"private");
    success(
        s.cogit()
            .args(["restore", "--from", "initial", "a", "--expect", id.trim()]),
    );
    assert_eq!(
        success(s.cogit().args(["cat", "-p", id.trim()])),
        b"private"
    );
    success(s.cogit().args(["forget", "a"]));
    failure(s.cogit().args(["restore", "--from", "initial", "a"]));
}

#[test]
fn collisions_locks_and_bad_paths_leave_source_and_index_untouched() {
    let s = setup();
    let w = &s.work;
    fs::write(w.join("a"), "edits").unwrap();
    fs::write(w.join("b"), "keep").unwrap();
    symlink(".cogit", w.join("link")).unwrap();
    let index = fs::read(w.join(".cogit/index")).unwrap();
    for dst in [
        "a",
        "b",
        "../c",
        ".git/config",
        "link/test",
        ".cogit/index",
        "b/nested",
    ] {
        failure(s.cogit().args(["mv", "a", dst]));
    }
    for name in ["index.lock", "HEAD.lock", "worktree-recovery"] {
        let lock = w.join(".cogit").join(name);
        fs::write(&lock, "busy").unwrap();
        failure(s.cogit().args(["mv", "a", "new"]));
        assert_eq!(fs::read(&lock).unwrap(), b"busy");
        fs::remove_file(lock).unwrap();
    }
    assert_eq!(index, fs::read(w.join(".cogit/index")).unwrap());
    assert_eq!(fs::read(w.join("a")).unwrap(), b"edits");
    assert_eq!(fs::read(w.join("b")).unwrap(), b"keep");
    assert!(!w.join("new").exists());
    assert!(!w.join(".cogit/test").exists());
}
