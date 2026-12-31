mod common;
use common::{failure, success, Sandbox};
use std::fs;

fn compare(s: &Sandbox) {
    let native = success(
        s.git()
            .args(["status", "--porcelain=v1", "-uall", "--no-renames"]),
    );
    for cmd in ["st", "status"] {
        assert_eq!(success(s.cogit().arg(cmd)), native);
    }
    for cached in [false, true] {
        let mut args = vec!["diff", "--name-status"];
        if cached {
            args.push("--cached");
        }
        assert_eq!(
            success(s.cogit().args(&args)),
            success(s.git().args(&args).arg("--no-renames"))
        );
    }
}

#[test]
fn save_records_only_the_index_and_git_agrees_on_both_diffs() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let w = &s.work;
    fs::write(w.join(".cogit/info/exclude"), b"/.cogit/\n").unwrap();
    fs::write(w.join("text"), b"A\n").unwrap();
    fs::write(w.join("empty"), b"").unwrap();
    fs::create_dir(w.join("dir")).unwrap();
    fs::write(w.join("dir/raw"), b"abc\0\xff").unwrap();
    success(s.cogit().args(["add", "-A"]));
    fs::write(w.join("text"), b"B\n").unwrap();
    fs::write(w.join("new"), "not staged").unwrap();
    compare(&s);
    let staged = success(s.cogit().args(["diff", "--cached"]));
    assert_eq!(success(s.cogit().args(["diff", "--staged"])), staged);
    let staged = String::from_utf8(staged).unwrap();
    assert!(
        staged.contains("Binary files differ")
            && staged.contains("+A\n")
            && !staged.contains("+B\n")
    );
    assert!(String::from_utf8(success(s.cogit().arg("diff")))
        .unwrap()
        .contains("-A\n+B\n"));
    let first = success(s.cogit().args(["save", "-m", "first"]));
    assert_eq!(first, success(s.git().args(["rev-parse", "HEAD"])));
    assert_eq!(success(s.git().args(["show", "HEAD:text"])), b"A\n");
    assert_eq!(
        success(s.git().args(["show", "HEAD:dir/raw"])),
        b"abc\0\xff"
    );
    assert_eq!(fs::read(w.join("text")).unwrap(), b"B\n");
    compare(&s);
    failure(s.cogit().args(["commit", "-m", "unchanged"]));
    success(s.cogit().args(["rm", "empty"]));
    success(s.cogit().args(["add", "text"]));
    compare(&s);
    success(s.cogit().args(["commit", "-m", "second"]));
    assert_eq!(success(s.git().args(["rev-parse", "HEAD^"])), first);
    assert_eq!(success(s.git().args(["show", "HEAD:text"])), b"B\n");
    assert_eq!(success(s.cogit().arg("status")), b"?? new\n");
    compare(&s);
}

#[test]
fn native_git_merge_with_clean_stages_must_keep_both_parents() {
    for refs in ["files", "reftable"] {
        let s = Sandbox::new();
        success(s.cogit().args(["init", "--ref-format", refs]));
        let git = |args: &[&str]| success(s.git().args(args));
        git(&["commit", "--allow-empty", "-m", "base"]);
        let first = git(&["rev-parse", "HEAD"]);
        git(&["switch", "-c", "topic"]);
        fs::write(s.work.join("incoming"), "from topic").unwrap();
        git(&["add", "incoming"]);
        git(&["commit", "-m", "other"]);
        let second = git(&["rev-parse", "HEAD"]);
        git(&["switch", "main"]);
        git(&["merge", "--no-ff", "--no-commit", "topic"]);
        assert!(git(&["ls-files", "-u"]).is_empty());
        let index = || fs::read(s.work.join(".cogit/index")).unwrap();
        let before = index();
        for args in [
            &["save", "wrong"][..],
            &["commit", "-m", "wrong"],
            &["shelve"],
        ] {
            let out = s.cogit().args(args).output().unwrap();
            assert!(
                !out.status.success(),
                "{refs}: {args:?} changed Git's pending merge"
            );
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(err.contains("Git merge"), "{err}");
            assert_eq!(index(), before);
            assert_eq!(git(&["rev-parse", "HEAD"]), first);
            assert_eq!(git(&["rev-parse", "MERGE_HEAD"]), second);
            assert_eq!(fs::read(s.work.join("incoming")).unwrap(), b"from topic");
        }
        let overview = String::from_utf8(success(&mut s.cogit())).unwrap();
        assert!(overview.contains("Git merge") && !overview.contains("Next save:"));
        git(&["commit", "-m", "both parents"]);
        assert_eq!(git(&["rev-parse", "HEAD^1"]), first);
        assert_eq!(git(&["rev-parse", "HEAD^2"]), second);
        assert_eq!(git(&["show", "HEAD:incoming"]), b"from topic");
    }
}

#[test]
fn a_failed_pick_notice_does_not_turn_a_published_save_into_a_failure() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let note = s.work.join("note");
    fs::write(&note, "picked").unwrap();
    success(s.cogit().args(["pick", "note"]));
    fs::write(&note, "later").unwrap();
    // A read-only descriptor makes the diagnostic write fail deterministically.
    let id = success(
        s.cogit()
            .args(["save", "picked version"])
            .stderr(fs::File::open(&note).unwrap()),
    );
    assert_eq!(success(s.git().args(["rev-parse", "HEAD"])), id);
    assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"picked");
    assert_eq!(fs::read(note).unwrap(), b"later");
}

#[test]
fn save_and_commit_share_setup_guidance_and_staged_results() {
    let mut outcomes = Vec::new();
    for command in ["commit", "save"] {
        let s = Sandbox::new();
        let help = String::from_utf8(success(s.cogit().args([command, "--help"]))).unwrap();
        assert!(help.contains("GIT_AUTHOR_NAME") && help.contains("GIT_COMMITTER_EMAIL"));
        assert!(help.contains("diff --cached"));
        success(s.cogit().arg("init"));
        fs::write(s.work.join("note"), b"A").unwrap();
        success(s.cogit().args(["add", "note"]));
        fs::write(s.work.join("note"), b"B").unwrap();
        let commit = || {
            let mut c = s.cogit();
            c.args([command, "-m", "record A"]);
            c
        };
        let missing = commit().env_remove("GIT_AUTHOR_NAME").output().unwrap();
        assert!(!missing.status.success() && missing.stdout.is_empty());
        let message = String::from_utf8(missing.stderr).unwrap();
        assert!(message.contains("GIT_AUTHOR_NAME") && message.contains("cogit commit --help"));
        assert!(!s.work.join(".cogit/refs/heads/main").exists());
        let id = success(&mut commit());
        assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"A");
        assert_eq!(success(s.cogit().arg("st")), b" M note\n");
        assert_eq!(fs::read(s.work.join("note")).unwrap(), b"B");
        outcomes.push((missing.status.code(), message, id));
    }
    assert_eq!(outcomes[0], outcomes[1]);
}

#[test]
fn missing_identity_empty_message_and_busy_locks_preserve_staged_and_working_bytes() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let w = &s.work;
    fs::write(w.join("file"), b"staged").unwrap();
    success(s.cogit().args(["add", "file"]));
    let index = fs::read(w.join(".cogit/index")).unwrap();
    fs::write(w.join("file"), b"edited").unwrap();
    for cmd in ["save", "commit"] {
        failure(s.cogit().args([cmd, "-m", "  "]));
        failure(
            s.cogit()
                .args([cmd, "-m", "msg"])
                .env_remove("GIT_AUTHOR_EMAIL"),
        );
        for name in ["HEAD.lock", "refs/heads/main.lock", "index.lock"] {
            let lock = w.join(".cogit").join(name);
            fs::write(&lock, "busy").unwrap();
            failure(s.cogit().args([cmd, "-m", "msg"]));
            assert_eq!(fs::read(&lock).unwrap(), b"busy");
            fs::remove_file(lock).unwrap();
        }
    }
    assert!(!w.join(".cogit/refs/heads/main").exists());
    assert_eq!(fs::read(w.join(".cogit/index")).unwrap(), index);
    assert_eq!(fs::read(w.join("file")).unwrap(), b"edited");
}
