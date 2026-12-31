mod common;
use common::{failure, success, Sandbox};
use std::fs;

fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("a"), "root").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "root"]));
    s
}

#[test]
fn deleted_branch_and_subbranch_keep_distinct_logs_across_replay() {
    for (first, second) in [("feature", "feature/x"), ("feature/x", "feature")] {
        let s = setup();
        let dir = s.work.join(".cogit");
        let tip = success(s.git().args(["rev-parse", "HEAD"]));
        let log = |name| success(s.cogit().args(["reflog", name]));
        success(s.cogit().args(["branch", first]));
        failure(s.cogit().args(["branch", second]));
        success(s.cogit().args(["branch", "-d", first]));
        let deleted = log(first);
        let raw = fs::read(dir.join(format!("logs/refs/heads/{first}"))).unwrap();
        assert_eq!(raw.split_inclusive(|b| *b == b'\n').count(), 2);
        let cursor = fs::read(dir.join("operations")).unwrap();
        for prefix in ["refs/heads", "logs/refs/heads"] {
            let lock = dir.join(format!("{prefix}/{first}.lock"));
            fs::write(&lock, "busy").unwrap();
            failure(s.cogit().args(["branch", second]));
            assert_eq!(fs::read(&lock).unwrap(), b"busy");
            assert_eq!(log(first), deleted);
            assert_eq!(fs::read(dir.join("operations")).unwrap(), cursor);
            fs::remove_file(lock).unwrap();
        }
        success(s.cogit().args(["branch", second]));
        assert_eq!(log(first), deleted);
        assert_eq!(success(s.git().args(["rev-parse", second])), tip);
        success(s.cogit().arg("gc"));
        success(s.cogit().arg("undo"));
        let second_deleted = log(second);
        success(s.cogit().args(["undo", "--preview"]));
        assert_eq!(log(first), deleted);
        success(s.cogit().arg("undo"));
        assert_eq!(success(s.git().args(["rev-parse", first])), tip);
        assert!(fs::read(dir.join(format!("logs/refs/heads/{first}")))
            .unwrap()
            .starts_with(&raw));
        assert_eq!(log(second), second_deleted);
        success(s.cogit().arg("redo"));
        success(s.cogit().arg("redo"));
        assert_eq!(success(s.git().args(["rev-parse", second])), tip);
        success(s.git().args(["fsck", "--strict"]));
    }
}

#[test]
fn native_packing_removes_parents_needed_for_expiry_locks() {
    let s = setup();
    let dir = s.work.join(".cogit");
    success(s.cogit().args(["branch", "feature/deep/x"]));
    success(s.git().args(["pack-refs", "--all"]));
    assert!(!dir.join("refs/heads/feature").exists());
    let packed = fs::read(dir.join("packed-refs")).unwrap();
    let log = dir.join("logs/refs/heads/feature/deep/x");
    let old = fs::read(&log).unwrap();
    let args = ["reflog", "expire", "feature/deep/x", "--expire=1100000000"];
    success(s.cogit().args(args));
    assert!(!dir.join("refs/heads/feature").exists());
    assert_eq!(fs::read(&log).unwrap(), old);
    success(s.cogit().args(args).arg("--apply"));
    assert_eq!(fs::read(log).unwrap(), b"");
    assert_eq!(fs::read(dir.join("packed-refs")).unwrap(), packed);
    assert!(!dir.join("refs/heads/feature/deep/x.lock").exists());
    success(s.cogit().arg("gc"));
}

#[test]
fn reject_case_collision_before_publishing_a_loose_ref() {
    let s = setup();
    success(s.cogit().args(["branch", "Topic"]));
    let dir = s.work.join(".cogit");
    let cursor = fs::read(dir.join("operations")).unwrap();
    let tip = String::from_utf8(success(s.git().args(["rev-parse", "Topic"]))).unwrap();
    let refs = success(s.git().arg("show-ref"));
    let operation_count = || {
        fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"operation-")
            })
            .count()
    };
    let count = operation_count();
    for command in ["branch", "switch"] {
        failure(s.cogit().args([command, "topic"]));
    }
    failure(s.cogit().args([
        "update-ref",
        "refs/heads/topic",
        tip.trim(),
        &"0".repeat(40),
    ]));
    assert_eq!(fs::read(dir.join("operations")).unwrap(), cursor);
    assert_eq!(success(s.git().arg("show-ref")), refs);
    assert_eq!(operation_count(), count);
    assert_eq!(success(s.cogit().arg("branch")), b"  Topic\n* main\n");
    success(s.cogit().arg("pack-refs"));
    success(s.cogit().args(["branch", "-d", "Topic"]));
}

#[test]
fn only_unlinked_deletion_records_may_move_out_of_the_way() {
    let s = setup();
    let dir = s.work.join(".cogit");
    success(s.cogit().args(["branch", "feature"]));
    let log = dir.join("logs/refs/heads/feature");
    let live = fs::read(&log).unwrap();
    success(s.cogit().args(["branch", "-d", "feature"]));
    let deleted = fs::read(&log).unwrap();
    let cursor = fs::read(dir.join("operations")).unwrap();
    let reject = || {
        failure(s.cogit().args(["branch", "feature/x"]));
        assert_eq!(fs::read(dir.join("operations")).unwrap(), cursor);
        assert!(!dir.join("refs/heads/feature/x").exists());
    };
    fs::write(&log, &live).unwrap();
    reject();
    assert_eq!(fs::read(&log).unwrap(), live);
    fs::write(&log, &deleted).unwrap();
    let alias = s.work.join("alias");
    fs::hard_link(&log, &alias).unwrap();
    reject();
    fs::remove_file(&log).unwrap();
    std::os::unix::fs::symlink(&alias, &log).unwrap();
    reject();
    assert!(log.is_symlink());
    assert_eq!(fs::read(alias).unwrap(), deleted);
}
