mod common;

use common::{failure, success, Sandbox};
use std::fs;

fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("note"), "first\n").unwrap();
    success(s.cogit().args(["track", "note"]));
    success(s.cogit().args(["save", "initial"]));
    s
}

fn git(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args)))
        .unwrap()
        .trim_end()
        .into()
}

fn head(s: &Sandbox) -> String {
    git(s, &["rev-parse", "HEAD"])
}

#[test]
fn show_reads_only_the_requested_commit_and_its_first_parent() {
    let s = setup();
    let first = head(&s);
    fs::write(s.work.join("note"), "second\n").unwrap();
    fs::write(s.work.join("binary"), b"\0\xff").unwrap();
    success(s.cogit().args(["track", "binary"]));
    success(s.cogit().args(["save", "update"]));
    fs::write(s.work.join("note"), "local edits\n").unwrap();
    fs::write(s.work.join(".cogit/index"), b"corrupt").unwrap();
    let show = String::from_utf8(success(s.cogit().arg("show"))).unwrap();
    assert!(show.starts_with(&format!("commit {}\n", head(&s))));
    assert!(show.contains("    update\n") && show.contains("-first\n+second\n"));
    assert!(show.contains("Binary files differ: binary"));
    assert!(!show.contains("local edits") && !show.contains("    initial\n"));
    let root = String::from_utf8(success(s.cogit().args(["show", &first]))).unwrap();
    assert!(root.contains("new file mode") && root.contains("+first\n"));
    let blob = git(&s, &["rev-parse", "HEAD:note"]);
    failure(s.cogit().args(["show", &blob]));
    failure(s.cogit().args(["show", "missing"]));
}

#[test]
fn amend_records_tracked_edits_preserving_author_parents_and_original_tip() {
    let s = setup();
    let first = head(&s);
    fs::write(s.work.join("note"), "second\n").unwrap();
    success(s.cogit().args(["save", "original"]));
    let old = head(&s);
    success(s.cogit().args(["branch", "other"]));
    failure(s.cogit().arg("amend"));
    failure(s.cogit().args(["amend", "  "]));
    fs::write(s.work.join("note"), "updated\n").unwrap();
    fs::write(s.work.join("new"), "tracked").unwrap();
    fs::write(s.work.join("private"), "untracked").unwrap();
    success(s.cogit().args(["track", "new"]));
    let result = success(
        s.cogit()
            .arg("amend")
            .env("GIT_AUTHOR_NAME", "Different")
            .env("GIT_COMMITTER_NAME", "Editor"),
    );
    assert_eq!(String::from_utf8(result).unwrap().trim(), head(&s));
    assert_ne!(head(&s), old);
    assert_eq!(
        git(&s, &["log", "-1", "--format=%an %ae %at %s", "HEAD"]),
        git(&s, &["log", "-1", "--format=%an %ae %at %s", &old])
    );
    assert_eq!(git(&s, &["log", "-1", "--format=%cn"]), "Editor");
    assert_eq!(git(&s, &["log", "-1", "--format=%P"]), first);
    assert_eq!(git(&s, &["show", "HEAD:note"]), "updated");
    assert_eq!(git(&s, &["show", "HEAD:new"]), "tracked");
    assert_eq!(git(&s, &["rev-parse", "other"]), old);
    assert_eq!(
        git(&s, &["show", &format!("refs/cogit/backup/{old}:note")]),
        "second"
    );
    assert_eq!(success(s.cogit().arg("status")), b"?? private\n");
    success(s.cogit().args(["amend", "reworded"]));
    assert_eq!(git(&s, &["log", "-1", "--format=%s"]), "reworded");
    assert_eq!(git(&s, &["rev-list", "--count", "HEAD"]), "2");
    success(s.git().args(["fsck", "--strict"]));
}

#[test]
fn unsave_keeps_later_edits_tracking_and_forgotten_paths_without_staging() {
    let s = setup();
    let first = head(&s);
    fs::write(s.work.join("new"), "saved").unwrap();
    success(s.cogit().args(["track", "new"]));
    success(s.cogit().args(["forget", "note"]));
    success(s.cogit().args(["save", "second"]));
    let old = head(&s);
    fs::write(s.work.join("note"), "private\n").unwrap();
    fs::write(s.work.join("new"), "edited later\n").unwrap();
    fs::write(s.work.join("pending"), "pending").unwrap();
    success(s.cogit().args(["track", "pending"]));
    success(s.cogit().arg("unsave"));
    assert_eq!(head(&s), first);
    assert_eq!(
        git(&s, &["rev-parse", &format!("refs/cogit/backup/{old}")]),
        old
    );
    assert_eq!(git(&s, &["ls-files"]), "new\npending");
    assert_eq!(fs::read(s.work.join("note")).unwrap(), b"private\n");
    let diff = String::from_utf8(success(s.cogit().arg("diff"))).unwrap();
    assert!(diff.contains("+edited later") && !diff.contains("private"));
    success(s.cogit().args(["save", "replacement"]));
    assert_eq!(git(&s, &["show", "HEAD:new"]), "edited later");
    assert_eq!(git(&s, &["ls-tree", "--name-only", "HEAD"]), "new\npending");
    success(s.git().args(["fsck", "--strict"]));
}

#[test]
fn unsave_first_save_returns_to_unborn_branch_and_allows_resaving() {
    let s = setup();
    success(s.cogit().args(["amend", "-m", "corrected"]));
    let old = head(&s);
    assert_eq!(git(&s, &["log", "-1", "--format=%P"]), "");
    fs::write(s.work.join("note"), "newer\n").unwrap();
    success(s.cogit().arg("unsave"));
    assert_eq!(git(&s, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert!(!s.work.join(".cogit/refs/heads/main").exists());
    assert_eq!(
        git(&s, &["show", &format!("refs/cogit/backup/{old}:note")]),
        "first"
    );
    assert_eq!(success(s.cogit().arg("status")), b" A note\n");
    failure(s.cogit().arg("unsave"));
    failure(s.cogit().arg("amend"));
    success(s.cogit().args(["save", "fresh start"]));
    assert_eq!(git(&s, &["show", "HEAD:note"]), "newer");
    assert_eq!(git(&s, &["rev-list", "--count", "HEAD"]), "1");
}

#[test]
fn rewrites_stop_on_locks_picks_and_ambiguous_refs() {
    let s = setup();
    let old = head(&s);
    let dir = s.work.join(".cogit");
    fs::write(s.work.join("note"), "local").unwrap();
    let reject = || {
        let index = fs::read(dir.join("index")).unwrap();
        failure(s.cogit().arg("unsave"));
        failure(s.cogit().args(["amend", "replacement"]));
        assert_eq!(head(&s), old);
        assert_eq!(fs::read(dir.join("index")).unwrap(), index);
        assert_eq!(fs::read(s.work.join("note")).unwrap(), b"local");
    };
    for path in [
        "HEAD.lock",
        "refs/heads/main.lock",
        "index.lock",
        "worktree-recovery",
        "packed-refs",
    ] {
        let lock = dir.join(path);
        fs::write(&lock, "").unwrap();
        reject();
        fs::remove_file(lock).unwrap();
    }
    fs::create_dir_all(dir.join("refs/cogit/backup")).unwrap();
    let lock = dir.join(format!("refs/cogit/backup/{old}.lock"));
    fs::write(&lock, "busy").unwrap();
    reject();
    assert_eq!(fs::read(&lock).unwrap(), b"busy");
    fs::remove_file(lock).unwrap();
    let backup = dir.join(format!("refs/cogit/backup/{old}"));
    fs::write(&backup, "ref: refs/heads/main\n").unwrap();
    reject();
    fs::remove_file(&backup).unwrap();
    success(s.cogit().args(["pick", "note"]));
    reject();
    success(s.cogit().args(["unpick", "note"]));
    fs::write(dir.join("HEAD"), format!("{old}\n")).unwrap();
    reject();
    assert!(!backup.exists());
    assert!(!dir.join("worktree-recovery").exists());
}

#[test]
fn show_uses_first_parent_for_merge_but_rewrites_require_a_linear_tip() {
    let s = setup();
    for (branch, path) in [("topic", "right"), ("main", "left")] {
        success(s.cogit().args(["switch", branch]));
        fs::write(s.work.join(path), path).unwrap();
        success(s.cogit().args(["track", path]));
        success(s.cogit().args(["save", path]));
    }
    success(s.cogit().args(["merge", "topic"]));
    let old = head(&s);
    let show = String::from_utf8(success(s.cogit().args(["show", "main"]))).unwrap();
    assert_eq!(show.matches("\nparent ").count(), 2);
    assert!(show.contains("+right") && !show.contains("+left"));
    failure(s.cogit().arg("unsave"));
    failure(s.cogit().args(["amend", "merge"]));
    assert_eq!(head(&s), old);
}
