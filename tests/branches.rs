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

// Build the target without creating any of its paths on the host filesystem.
fn native_branch(s: &Sandbox, parts: &[&str]) {
    let mut id = success(s.git().args(["rev-parse", "HEAD:a"]));
    let mut kind = "100644 blob";
    for name in parts.iter().rev() {
        let oid = std::str::from_utf8(&id).unwrap().trim();
        id = success_with_input(
            s.git().arg("mktree"),
            format!("{kind} {oid}\t{name}\n").as_bytes(),
        );
        kind = "040000 tree";
    }
    let tree = std::str::from_utf8(&id).unwrap().trim();
    let commit = success(
        s.git()
            .args(["commit-tree", tree, "-p", "HEAD", "-m", "native target"]),
    );
    fs::write(s.work.join(".cogit/refs/heads/incoming"), commit).unwrap();
}

#[test]
fn preflight_checks_every_component_even_below_missing_parents() {
    let s = setup();
    let w = &s.work;
    let limit = "x".repeat(255);
    let long = "x".repeat(256);
    let before = state(&s);
    let incoming = w.join("fresh");
    for parts in [
        vec!["fresh", long.as_str()],
        vec!["fresh", &long, "leaf"],
        vec!["fresh", "sub", &long],
    ] {
        native_branch(&s, &parts);
        for command in ["switch", "merge"] {
            failure(s.cogit().args([command, "incoming"]));
            assert!(
                !incoming.exists(),
                "preflight created a parent during {command}"
            );
            assert_eq!(state(&s), before);
            assert!(!w.join(".cogit/worktree-recovery").exists());
            assert!(success(s.cogit().arg("status")).is_empty());
        }
    }
    // The same path at the supported boundary is valid, but neither identical
    // nor conflicting user content gives permission to replace it.
    native_branch(&s, &["fresh", &limit]);
    fs::create_dir(&incoming).unwrap();
    let file = incoming.join(&limit);
    for bytes in [b"main\n".as_slice(), b"user bytes"] {
        fs::write(&file, bytes).unwrap();
        failure(s.cogit().args(["switch", "incoming"]));
        assert_eq!(fs::read(&file).unwrap(), bytes);
        assert_eq!(state(&s), before);
        assert!(!w.join(".cogit/worktree-recovery").exists());
    }
    fs::remove_file(&file).unwrap();
    fs::remove_dir(&incoming).unwrap();
    success(s.cogit().args(["switch", "incoming"]));
    assert_eq!(fs::read(&file).unwrap(), b"main\n");
    success(s.cogit().args(["switch", "main"]));
    assert_eq!(state(&s), before);
    success(s.git().args(["fsck", "--full"]));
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

#[test]
fn branch_rename_moves_history_through_undo_and_redo() {
    for packed in [false, true] {
        let s = setup();
        let git = s.work.join(".cogit");
        if packed {
            success(s.cogit().args(["switch", "topic/x"]));
            success(s.git().args(["pack-refs", "--all"]));
            assert!(!git.join("refs/heads/topic/x").exists());
        }
        let src = git.join("logs/refs/heads/topic/x");
        let dst = git.join("logs/refs/heads/next/y");
        let cursor = git.join("operations");
        let before = fs::read(&cursor).unwrap();
        let original = fs::read(&src).unwrap();
        let root = success(s.git().args(["rev-parse", "topic/x@{1}"]));
        success(s.cogit().args(["branch", "-m", "topic/x", "next/y"]));
        let renamed = fs::read(&dst).unwrap();
        assert!(renamed.starts_with(&original));
        let after = fs::read(&cursor).unwrap();
        common::interrupt_before_cursor(&s, &before, &after);
        success(s.cogit().arg("recover"));
        assert_eq!(fs::read(&cursor).unwrap(), after);
        assert_eq!(fs::read(&dst).unwrap(), renamed);
        assert!(!src.exists());
        assert_eq!(success(s.git().args(["rev-parse", "next/y@{2}"])), root);
        assert_eq!(success(s.cogit().args(["rev", "next/y@{2}"])), root);
        success(s.cogit().arg("undo"));
        let undone = fs::read(&src).unwrap();
        assert!(undone.starts_with(&renamed));
        assert!(!dst.exists());
        success(s.cogit().arg("redo"));
        assert!(fs::read(&dst).unwrap().starts_with(&undone));
        assert!(!src.exists());
        success(s.git().args(["fsck", "--strict"]));
    }
}

#[test]
fn branch_rename_refuses_stale_or_locked_logs_before_publication() {
    let s = setup();
    let git = s.work.join(".cogit");
    let logs = git.join("logs/refs/heads");
    let original = fs::read(logs.join("topic/x")).unwrap();
    let before = state(&s);
    for path in ["topic/x.lock", "next.lock", "next"] {
        fs::write(logs.join(path), &original).unwrap();
        failure(s.cogit().args(["branch", "-m", "topic/x", "next"]));
        assert_eq!(state(&s), before);
        assert_eq!(fs::read(logs.join("topic/x")).unwrap(), original);
        assert_eq!(fs::read(logs.join(path)).unwrap(), original);
        assert!(!git.join("refs/heads/next").exists());
        assert!(!git.join("worktree-recovery").exists());
        fs::remove_file(logs.join(path)).unwrap();
        assert!(!logs.join("next").exists());
    }
}

#[test]
fn branch_rename_rejects_unsafe_paths_and_preserves_native_bytes() {
    let s = setup();
    let logs = s.work.join(".cogit/logs/refs/heads");
    let src = logs.join("topic/x");
    let dst = logs.join("next");
    let mut bytes = fs::read(&src).unwrap();
    bytes.pop();
    bytes.extend_from_slice(b"\xff\n");
    fs::write(&src, &bytes).unwrap();
    let rename = ["branch", "-m", "topic/x", "next"];
    symlink(&src, &dst).unwrap();
    failure(s.cogit().args(rename));
    assert!(dst.is_symlink());
    fs::remove_file(&dst).unwrap();
    let alias = s.work.join("alias");
    fs::hard_link(&src, &alias).unwrap();
    failure(s.cogit().args(rename));
    assert!(!dst.exists());
    assert_eq!(fs::read(&alias).unwrap(), bytes);
    fs::remove_file(alias).unwrap();
    success(s.cogit().args(rename));
    assert!(fs::read(dst).unwrap().starts_with(&bytes));
    assert!(!src.exists());
}
