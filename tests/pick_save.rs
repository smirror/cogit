mod common;
use common::{failure, success, Sandbox};
use std::fs;

fn init() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    s
}

#[test]
fn overview_and_save_distinguish_picked_bytes_from_later_edits() {
    let s = init();
    let note = s.work.join("note");
    fs::write(&note, "first\n").unwrap();
    let overview = || String::from_utf8(success(&mut s.cogit())).unwrap();
    let before = overview();
    assert!(
        before.contains("Branch: main") && before.contains("New") && before.contains("cogit track")
    );
    assert!(!s.work.join(".cogit/index").exists());
    success(s.cogit().args(["pick", "note"]));
    fs::write(&note, "later\n").unwrap();
    let picked = overview();
    assert!(picked.contains("Picked") && picked.contains("Modified"));
    assert!(picked.contains("cogit unpick") && picked.contains("cogit save"));
    assert_eq!(picked.matches("note").count(), 2);
    assert_eq!(success(s.cogit().arg("status")), b"AM note\n");
    for args in [&["save"][..], &["save", " "], &["save", "one", "-m", "two"]] {
        failure(s.cogit().args(args));
    }
    success(s.cogit().args(["save", "first version"]));
    assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"first\n");
    assert_eq!(
        success(s.git().args(["log", "-1", "--format=%s"])),
        b"first version\n"
    );
    assert_eq!(fs::read(note).unwrap(), b"later\n");
    assert_eq!(success(s.cogit().arg("st")), b" M note\n");
    // Once the legacy pick is saved, ordinary tracked edits need no new pick.
    assert!(overview().contains("cogit save"));
    assert!(!overview().contains("cogit pick"));
}

#[test]
fn picking_an_unchanged_file_does_not_freeze_later_edits() {
    let s = init();
    let note = s.work.join("note");
    fs::write(&note, "A\n").unwrap();
    success(s.cogit().args(["track", "note"]));
    success(s.cogit().args(["save", "baseline"]));
    success(s.cogit().args(["pick", "note"]));
    fs::write(&note, "B\n").unwrap();
    assert!(success(s.cogit().args(["diff", "--cached"])).is_empty());
    success(s.cogit().args(["save", "later edit"]));
    assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"B\n");
    assert_eq!(success(s.git().args(["show", "HEAD^:note"])), b"A\n");
    assert!(success(s.cogit().arg("status")).is_empty());
}

#[test]
fn unpick_before_first_save_is_scoped_and_atomic() {
    let s = init();
    let w = &s.work;
    fs::create_dir(w.join("dir")).unwrap();
    for file in ["dir/a", "dir/b", "dir2"] {
        fs::write(w.join(file), file).unwrap();
    }
    success(s.cogit().args(["pick", "."]));
    let index = w.join(".cogit/index");
    let before = fs::read(&index).unwrap();
    for args in [
        &["unpick"][..],
        &["unpick", "dir", "missing"],
        &["unpick", "../dir2"],
    ] {
        failure(s.cogit().args(args));
        assert_eq!(fs::read(&index).unwrap(), before);
    }
    success(s.cogit().current_dir(w.join("dir")).args(["unpick", "."]));
    assert_eq!(success(s.git().arg("ls-files")), b"dir2\n");
    success(
        s.cogit()
            .current_dir(w.join("dir"))
            .args(["unpick", "--all"]),
    );
    assert!(success(s.git().arg("ls-files")).is_empty());
    for file in ["dir/a", "dir/b", "dir2"] {
        assert_eq!(fs::read_to_string(w.join(file)).unwrap(), file);
    }
}

#[test]
fn unpick_restores_only_index_entries_including_deletions() {
    let s = init();
    let w = &s.work;
    for file in ["edited", "removed"] {
        fs::write(w.join(file), "original").unwrap();
    }
    success(s.cogit().args(["pick", "-A"]));
    success(s.cogit().args(["save", "base"]));
    assert!(String::from_utf8(success(&mut s.cogit()))
        .unwrap()
        .contains("clean"));
    fs::write(w.join("edited"), "picked").unwrap();
    fs::remove_file(w.join("removed")).unwrap();
    fs::write(w.join("new"), "new").unwrap();
    success(s.cogit().args(["pick", "."]));
    fs::write(w.join("edited"), "later").unwrap();
    let lock = w.join(".cogit/index.lock");
    fs::write(&lock, "busy").unwrap();
    failure(s.cogit().args(["unpick", "."]));
    assert_eq!(fs::read(&lock).unwrap(), b"busy");
    fs::remove_file(lock).unwrap();
    success(s.cogit().args(["unpick", "removed", "edited"]));
    assert_eq!(success(s.git().args(["show", ":edited"])), b"original");
    assert_eq!(success(s.git().args(["show", ":removed"])), b"original");
    assert_eq!(
        success(s.cogit().arg("status")),
        b" M edited\nA  new\n D removed\n"
    );
    assert_eq!(fs::read(w.join("edited")).unwrap(), b"later");
    assert!(!w.join("removed").exists());
}

#[test]
fn switch_creates_once_and_never_resets_an_existing_branch() {
    let s = init();
    let w = &s.work;
    failure(s.cogit().args(["switch", "topic"]));
    fs::write(w.join("a"), "base").unwrap();
    success(s.cogit().args(["pick", "a"]));
    success(s.cogit().args(["save", "base"]));
    let base = success(s.git().args(["rev-parse", "HEAD"]));
    assert_eq!(
        success(s.cogit().args(["switch", "topic"])),
        b"Created and switched to topic\n"
    );
    assert_eq!(success(s.git().args(["rev-parse", "topic"])), base);
    fs::write(w.join("a"), "work").unwrap();
    assert_eq!(
        success(s.cogit().args(["switch", "topic"])),
        b"Already on topic\n"
    );
    failure(s.cogit().args(["switch", "typo"]));
    success(s.cogit().args(["pick", "a"]));
    failure(s.cogit().args(["switch", "typo"]));
    assert!(!w.join(".cogit/refs/heads/typo").exists());
    success(s.cogit().args(["save", "work"]));
    assert_eq!(
        success(s.cogit().args(["switch", "main"])),
        b"Switched to main\n"
    );
    assert_eq!(success(s.git().args(["rev-parse", "HEAD"])), base);
    assert_eq!(fs::read(w.join("a")).unwrap(), b"base");
    success(s.cogit().args(["switch", "topic"]));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"work");
    for path in ["HEAD.lock", "refs/heads/new.lock"] {
        let lock = w.join(".cogit").join(path);
        fs::write(&lock, "busy").unwrap();
        failure(s.cogit().args(["switch", "new"]));
        assert!(!w.join(".cogit/refs/heads/new").exists());
        assert_eq!(fs::read(&lock).unwrap(), b"busy");
        fs::remove_file(lock).unwrap();
    }
    assert_eq!(
        success(s.git().args(["symbolic-ref", "--short", "HEAD"])),
        b"topic\n"
    );
}
