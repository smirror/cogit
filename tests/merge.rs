mod common;
use common::{failure, success, Sandbox};
use std::fs;

fn commit(s: &Sandbox, msg: &str) -> String {
    success(s.cogit().args(["add", "-A"]));
    String::from_utf8(success(s.cogit().args(["commit", "-m", msg])))
        .unwrap()
        .trim()
        .to_string()
}
fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for name in ["a", "b", "c"] {
        fs::write(s.work.join(name), name).unwrap();
    }
    commit(&s, "root");
    success(s.cogit().args(["branch", "feature"]));
    success(s.cogit().args(["switch", "feature"]));
    s
}

#[test]
fn fast_forward_then_merge_independent_paths_and_verify_both_parents() {
    let s = setup();
    let w = &s.work;
    fs::write(w.join("a"), b"new").unwrap();
    let ff = commit(&s, "forward");
    success(s.cogit().args(["switch", "main"]));
    let out = success(s.cogit().args(["merge", "feature"]));
    assert_eq!(out, format!("Fast-forward {ff}\n").as_bytes());
    assert_eq!(fs::read(w.join("a")).unwrap(), b"new");
    assert_eq!(
        success(s.git().args(["symbolic-ref", "HEAD"])),
        b"refs/heads/main\n"
    );
    fs::write(w.join("a"), b"main").unwrap();
    let left = commit(&s, "left");
    success(s.cogit().args(["switch", "feature"]));
    fs::write(w.join("b"), b"other").unwrap();
    fs::write(w.join("binary"), b"\0\xff").unwrap();
    success(s.cogit().args(["rm", "c"]));
    let right = commit(&s, "right");
    success(s.cogit().args(["switch", "main"]));
    success(s.cogit().args(["merge", "feature"]));
    assert_eq!(
        success(s.git().args(["log", "-1", "--format=%P"])),
        format!("{left} {right}\n").as_bytes()
    );
    for (path, bytes) in [
        ("a", b"main".as_slice()),
        ("b", b"other"),
        ("binary", b"\0\xff"),
    ] {
        assert_eq!(
            success(s.git().args(["show", &format!("HEAD:{path}")])),
            bytes
        );
        assert_eq!(fs::read(w.join(path)).unwrap(), bytes);
    }
    assert!(!w.join("c").exists());
    assert!(success(s.cogit().arg("status")).is_empty());
    assert_eq!(
        success(s.cogit().args(["merge", "feature"])),
        b"Already up to date\n"
    );
    success(s.git().args(["fsck", "--full"]));
}

fn state(s: &Sandbox) -> Vec<Option<Vec<u8>>> {
    [
        "a",
        "b",
        "c",
        "d",
        ".cogit/HEAD",
        ".cogit/index",
        ".cogit/refs/heads/main",
        ".cogit/refs/heads/feature",
    ]
    .iter()
    .map(|name| fs::read(s.work.join(name)).ok())
    .collect()
}
#[test]
fn modify_delete_and_add_conflicts_never_partially_apply_other_paths() {
    for (path, delete) in [("a", false), ("a", true), ("d", false)] {
        let s = setup();
        let w = &s.work;
        fs::write(w.join(path), b"feature").unwrap();
        fs::write(w.join("b"), b"unrelated change").unwrap();
        commit(&s, "theirs");
        success(s.cogit().args(["switch", "main"]));
        if delete {
            fs::remove_file(w.join(path)).unwrap();
        } else {
            fs::write(w.join(path), b"ours").unwrap();
        }
        commit(&s, "ours");
        let before = state(&s);
        let out = s.cogit().args(["merge", "feature"]).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(String::from_utf8(out.stderr)
            .unwrap()
            .contains("merge conflict"));
        assert_eq!(state(&s), before);
        assert!(!w.join(".cogit/worktree-recovery").exists());
    }
}

#[test]
fn fast_forward_refuses_dirty_untracked_or_locked_targets() {
    let s = setup();
    let w = &s.work;
    fs::write(w.join("d"), b"feature").unwrap();
    commit(&s, "new file");
    success(s.cogit().args(["switch", "main"]));
    for name in ["d", ".cogit/refs/heads/main.lock", "a"] {
        let path = w.join(name);
        fs::write(&path, b"preserve").unwrap();
        let before = state(&s);
        failure(s.cogit().args(["merge", "feature"]));
        assert_eq!(state(&s), before);
        assert_eq!(fs::read(&path).unwrap(), b"preserve");
        fs::remove_file(path).unwrap();
    }
}
