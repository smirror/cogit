mod common;
use common::{failure, success, Sandbox};
use std::fs;

fn init() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    s
}

#[test]
fn track_once_saves_current_bytes_not_untracked_neighbors() {
    let s = init();
    let w = &s.work;
    fs::write(w.join("note"), "first\n").unwrap();
    fs::write(w.join("private"), "secret\n").unwrap();
    failure(s.cogit().args(["save", "nothing tracked"]));
    success(s.cogit().args(["track", "note"]));
    let id = success(s.cogit().args(["hash", "note"]));
    failure(
        s.cogit()
            .args(["cat", "-p", std::str::from_utf8(&id).unwrap().trim()]),
    );
    fs::write(w.join("note"), "second\n").unwrap();
    let summary = String::from_utf8(success(&mut s.cogit())).unwrap();
    assert!(
        summary.contains("note") && summary.contains("private") && summary.contains("cogit track")
    );
    assert!(!summary.to_lowercase().contains("pick"));
    assert_eq!(
        success(
            s.git()
                .args(["status", "--porcelain", "--", "note", "private"])
        ),
        b" A note\n?? private\n"
    );
    let diff = String::from_utf8(success(s.cogit().arg("diff"))).unwrap();
    assert!(diff.contains("+second\n") && !diff.contains("secret"));
    success(s.cogit().args(["save", "initial"]));
    assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"second\n");
    assert_eq!(
        success(s.git().args(["ls-tree", "--name-only", "HEAD"])),
        b"note\n"
    );
    fs::write(w.join("note"), "third\n").unwrap();
    success(s.cogit().args(["save", "again"]));
    assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"third\n");
    assert_eq!(success(s.cogit().arg("status")), b"?? private\n");
    failure(s.cogit().args(["save", "no changes"]));
    fs::remove_file(w.join("note")).unwrap();
    success(s.cogit().args(["save", "gone"]));
    assert!(success(s.git().args(["ls-tree", "HEAD"])).is_empty());
    success(s.git().args(["fsck", "--strict"]));
}

#[test]
fn save_paths_leave_other_edits_additions_and_removals_pending() {
    let s = init();
    let w = &s.work;
    fs::create_dir(w.join("d")).unwrap();
    for p in ["d/a", "b", "c"] {
        fs::write(w.join(p), p).unwrap();
    }
    success(s.cogit().args(["track", "."]));
    success(
        s.cogit()
            .current_dir(w.join("d"))
            .args(["save", "only d", "."]),
    );
    assert_eq!(
        success(s.git().args(["ls-tree", "-r", "--name-only", "HEAD"])),
        b"d/a\n"
    );
    success(s.cogit().args(["save", "others"]));
    fs::write(w.join("d/a"), "new a").unwrap();
    fs::write(w.join("b"), "new b").unwrap();
    success(s.cogit().args(["forget", "c"]));
    success(s.cogit().args(["save", "only b", "b"]));
    assert_eq!(success(s.git().args(["show", "HEAD:c"])), b"c");
    assert_eq!(success(s.git().args(["show", "HEAD:d/a"])), b"d/a");
    assert_eq!(success(s.git().args(["show", "HEAD:b"])), b"new b");
    success(s.cogit().args(["save", "rest"]));
    assert_eq!(success(s.git().args(["show", "HEAD:d/a"])), b"new a");
    assert_eq!(success(s.cogit().arg("status")), b"?? c\n");
    assert_eq!(fs::read(w.join("c")).unwrap(), b"c");
    failure(s.cogit().args(["save", "not tracked", "c"]));
}

#[test]
fn forget_and_track_are_reversible_and_never_replace_local_edits() {
    let s = init();
    let w = &s.work;
    fs::write(w.join("file"), "original\n").unwrap();
    success(s.cogit().args(["track", "file"]));
    failure(s.cogit().args(["restore", "file"]));
    success(s.cogit().args(["forget", "file"]));
    failure(s.cogit().args(["save", "nothing"]));
    success(s.cogit().args(["track", "file"]));
    success(s.cogit().args(["save", "first"]));
    fs::write(w.join("file"), "personal\n").unwrap();
    success(s.cogit().args(["forget", "file"]));
    let diff = String::from_utf8(success(s.cogit().arg("diff"))).unwrap();
    assert!(diff.contains("-original") && !diff.contains("personal"));
    success(s.cogit().args(["track", "file"]));
    assert_eq!(success(s.cogit().arg("status")), b" M file\n");
    success(s.cogit().args(["forget", "file"]));
    success(s.cogit().args(["save", "stop tracking"]));
    assert!(success(s.git().args(["ls-tree", "HEAD"])).is_empty());
    assert_eq!(fs::read(w.join("file")).unwrap(), b"personal\n");
}

#[test]
fn git_intent_to_add_round_trips_and_new_files_do_not_get_registered_implicitly() {
    let s = init();
    let w = &s.work;
    fs::write(w.join("native"), "from git").unwrap();
    success(s.git().args(["add", "-N", "native"]));
    fs::write(w.join("native"), "updated").unwrap();
    fs::write(w.join("empty"), "").unwrap();
    fs::write(w.join(".gitignore"), "*.tmp\n").unwrap();
    fs::write(w.join("ignored.tmp"), "ignored").unwrap();
    success(s.cogit().args(["track", "."]));
    fs::write(w.join("later"), "untracked").unwrap();
    assert_eq!(
        success(s.git().args(["ls-files"])),
        b".gitignore\nempty\nnative\n"
    );
    assert_eq!(fs::read(w.join(".cogit/index")).unwrap()[7], 3);
    success(s.cogit().args(["save", "track once"]));
    assert_eq!(fs::read(w.join(".cogit/index")).unwrap()[7], 2);
    assert_eq!(success(s.git().args(["show", "HEAD:native"])), b"updated");
    assert_eq!(success(s.git().args(["show", "HEAD:empty"])), b"");
    assert_eq!(success(s.cogit().arg("status")), b"?? later\n");
}

#[test]
fn a_native_pick_cannot_be_silently_replaced_by_tracking() {
    let s = init();
    let w = &s.work;
    fs::write(w.join("a"), "picked").unwrap();
    success(s.git().args(["add", "a"]));
    fs::write(w.join("a"), "later").unwrap();
    failure(s.cogit().args(["track", "a"]));
    failure(s.cogit().args(["forget", "a"]));
    failure(s.cogit().args(["save", "conflict", "a"]));
    success(s.cogit().args(["save", "picked"]));
    assert_eq!(success(s.git().args(["show", "HEAD:a"])), b"picked");
    success(s.cogit().args(["save", "latest"]));
    assert_eq!(success(s.git().args(["show", "HEAD:a"])), b"later");
}

#[test]
fn failures_do_not_publish_partial_tracking_or_saves() {
    let s = init();
    let w = &s.work;
    fs::write(w.join(".gitignore"), "private\n").unwrap();
    fs::write(w.join("private"), "secret").unwrap();
    fs::write(w.join("a"), "local").unwrap();
    std::os::unix::fs::symlink("private", w.join("link")).unwrap();
    for arg in ["private", "missing", "../a", "link", ".cogit/config"] {
        failure(s.cogit().args(["track", "a", arg]));
        assert!(!w.join(".cogit/index").exists());
    }
    success(s.cogit().args(["track", "a"]));
    let original = fs::read(w.join(".cogit/index")).unwrap();
    failure(s.cogit().args(["forget", "a", "unknown"]));
    failure(s.cogit().args(["save", "mixed", "a", "private"]));
    failure(
        s.cogit()
            .args(["save", "first"])
            .env_remove("GIT_AUTHOR_NAME"),
    );
    for path in [
        "index.lock",
        "HEAD.lock",
        "refs/heads/main.lock",
        "worktree-recovery",
    ] {
        let lock = w.join(".cogit").join(path);
        fs::write(&lock, "busy").unwrap();
        failure(s.cogit().args(["save", "first"]));
        assert_eq!(fs::read(&lock).unwrap(), b"busy");
        fs::remove_file(lock).unwrap();
    }
    assert_eq!(fs::read(w.join(".cogit/index")).unwrap(), original);
    assert!(!w.join(".cogit/refs/heads/main").exists());
    assert_eq!(fs::read(w.join("a")).unwrap(), b"local");
}
