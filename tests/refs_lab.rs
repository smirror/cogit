mod common;
use common::{failure, success, success_with_input, Sandbox};
use std::fs;

fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("a"), b"one\n").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "first"]));
    s
}

fn git(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args)))
        .unwrap()
        .trim()
        .into()
}

#[test]
fn reflog_is_an_append_only_movement_log_not_the_undo_cursor() {
    let s = setup();
    let dir = s.work.join(".cogit");
    let root = git(&s, &["rev-parse", "HEAD"]);
    let log = || fs::read_to_string(dir.join("logs/HEAD")).unwrap();
    assert!(log().starts_with(&format!(
        "{} {root} CoGit Test <test@example.com> ",
        "0".repeat(40)
    )));
    assert_eq!(
        log(),
        fs::read_to_string(dir.join("logs/refs/heads/main")).unwrap()
    );
    success(s.cogit().args(["switch", "topic"]));
    fs::write(s.work.join("a"), b"two\n").unwrap();
    success(s.cogit().args(["save", "second"]));
    let second = git(&s, &["rev-parse", "HEAD"]);
    success(s.cogit().args(["switch", "main"]));
    let snapshot = log();
    success(s.cogit().args(["undo", "--preview"]));
    assert_eq!(log(), snapshot);
    success(s.cogit().arg("undo"));
    success(s.cogit().arg("redo"));
    assert!(log().starts_with(&snapshot));
    assert_eq!(log().lines().count(), 6);
    assert!(log().contains("checkout: moving from main to topic"));
    assert_eq!(
        git(&s, &["reflog", "--format=%H", "HEAD"]),
        format!("{root}\n{second}\n{root}\n{second}\n{root}\n{root}")
    );
    assert_eq!(
        success(s.cogit().arg("reflog")),
        success(s.git().args(["reflog", "--format=%H %gD: %gs", "HEAD"]))
    );
    let cursor = fs::read(dir.join("operations")).unwrap();
    let before = log();
    failure(s.cogit().args(["update-ref", "HEAD", &second, &second]));
    assert_eq!(log(), before);
    success(
        s.cogit()
            .args(["update-ref", "refs/heads/main", &second, &root]),
    );
    assert!(log()
        .lines()
        .last()
        .unwrap()
        .starts_with(&format!("{root} {second} ")));
    assert_eq!(fs::read(dir.join("operations")).unwrap(), cursor);
    success(
        s.git()
            .args(["update-ref", "-m", "native", "HEAD", &root, &second]),
    );
    assert_eq!(
        success(s.cogit().args(["reflog", "main"])),
        success(s.git().args(["reflog", "--format=%H %gD: %gs", "main"]))
    );
}

#[test]
fn annotated_tag_identity_raw_bytes_nested_peel_and_replay_match_git() {
    let s = setup();
    let args = ["tag", "-a", "release", "-m", "v1"];
    success(s.git().args(args));
    let native = git(&s, &["rev-parse", "release"]);
    let raw = success(s.git().args(["cat-file", "-p", "release"]));
    assert_eq!(success(s.cogit().args(["cat-file", "-p", "release"])), raw);
    success(s.git().args(["tag", "-d", "release"]));
    success(s.cogit().args(args));
    assert_eq!(git(&s, &["rev-parse", "release"]), native);
    assert_eq!(
        success(s.cogit().args(["cat-file", "-t", "release"])),
        b"tag\n"
    );
    assert_eq!(
        success(s.cogit().args(["cat-file", "-s", "release"])),
        format!("{}\n", raw.len()).as_bytes()
    );
    success(
        s.git()
            .args(["tag", "-a", "outer", "release", "-m", "nested"]),
    );
    assert_eq!(
        success(s.cogit().args(["log", "outer"])),
        success(s.cogit().arg("log"))
    );
    let refs = success(s.git().args(["show-ref", "-d"]));
    let cursor = fs::read(s.work.join(".cogit/operations")).unwrap();
    success(s.cogit().args(["pack-refs", "--all"]));
    assert_eq!(fs::read(s.work.join(".cogit/operations")).unwrap(), cursor);
    assert_eq!(success(s.git().args(["show-ref", "-d"])), refs);
    assert!(!s.work.join(".cogit/refs/tags/release").exists());
    for spec in [
        "outer",
        "outer^{}",
        "release^{commit}",
        "release",
        &format!("{native}^{{}}"),
    ] {
        assert_eq!(
            success(s.cogit().args(["rev", spec])),
            success(s.git().args(["rev-parse", spec]))
        );
    }
    success(s.cogit().args(["tag", "-d", "release"]));
    failure(s.cogit().args(["rev", "release"]));
    success(s.cogit().arg("undo"));
    assert_eq!(git(&s, &["rev-parse", "release"]), native);
    success(s.cogit().arg("redo"));
    failure(s.git().args(["rev-parse", "--verify", "release"]));
    success(s.git().args(["fsck", "--strict"]));
}

#[test]
fn packed_shadow_is_removed_before_deleting_or_renaming_a_loose_tip() {
    let s = setup();
    let first = git(&s, &["rev-parse", "HEAD"]);
    success(s.cogit().args(["branch", "side"]));
    success(s.git().args(["pack-refs", "--all"]));
    assert_eq!(success(s.cogit().arg("branch")), b"* main\n  side\n");
    success(s.cogit().args(["switch", "side"]));
    fs::write(s.work.join("a"), "second").unwrap();
    success(s.cogit().args(["save", "second"]));
    let tip = git(&s, &["rev-parse", "side"]);
    assert_ne!(first, tip);
    assert_eq!(
        success(s.cogit().args(["rev", "side"])),
        format!("{tip}\n").as_bytes()
    );
    success(s.cogit().args(["branch", "-m", "side", "renamed"]));
    failure(s.cogit().args(["rev", "side"]));
    assert_eq!(git(&s, &["symbolic-ref", "HEAD"]), "refs/heads/renamed");
    success(s.cogit().arg("pack-refs"));
    success(s.cogit().arg("undo"));
    assert_eq!(git(&s, &["rev-parse", "side"]), tip);
    failure(s.cogit().args(["rev", "renamed"]));
    success(s.cogit().arg("redo"));
    success(s.cogit().args(["branch", "-d", "main"]));
    failure(s.cogit().args(["rev", "main"]));
    success(s.cogit().arg("undo"));
    assert_eq!(git(&s, &["rev-parse", "main"]), first);
    success(s.git().args(["fsck", "--strict"]));
}

#[test]
fn packed_first_save_can_be_unsaved_and_replayed() {
    let s = setup();
    let id = git(&s, &["rev-parse", "HEAD"]);
    success(s.git().args(["pack-refs", "--all"]));
    success(s.cogit().arg("unsave"));
    failure(s.cogit().args(["rev", "HEAD"]));
    assert_eq!(
        git(&s, &["rev-parse", &format!("refs/cogit/backup/{id}")]),
        id
    );
    success(s.cogit().arg("undo"));
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), id);
    success(s.cogit().arg("pack-refs"));
    success(s.cogit().arg("redo"));
    failure(s.cogit().args(["rev", "HEAD"]));
    assert_eq!(fs::read(s.work.join("a")).unwrap(), b"one\n");
}

#[test]
fn never_delete_noncommit_or_mistyped_annotated_targets() {
    let s = setup();
    let blob = git(&s, &["rev-parse", "HEAD:a"]);
    success(s.git().args(["tag", "-a", "data", &blob, "-m", "blob"]));
    success(s.git().args(["pack-refs", "--all"]));
    let raw =
        format!("object {blob}\ntype commit\ntag bad\ntagger A <a@b> 1 +0000\n\nwrong type\n");
    let id = success_with_input(
        s.git()
            .args(["hash-object", "--literally", "-t", "tag", "-w", "--stdin"]),
        raw.as_bytes(),
    );
    fs::write(s.work.join(".cogit/refs/tags/bad"), id).unwrap();
    failure(s.cogit().args(["rev", "bad^{}"]));
    failure(s.cogit().args(["rev", "data^{commit}"]));
    assert_eq!(
        success(s.cogit().args(["rev", "data^{}"])),
        format!("{blob}\n").as_bytes()
    );
    let cursor = fs::read(s.work.join(".cogit/operations")).unwrap();
    for name in ["data", "bad"] {
        let original = git(&s, &["rev-parse", name]);
        failure(s.cogit().args(["tag", "-d", name]));
        assert_eq!(git(&s, &["rev-parse", name]), original);
        assert_eq!(fs::read(s.work.join(".cogit/operations")).unwrap(), cursor);
    }
}

#[test]
fn conflicts_malformed_packed_records_and_foreign_locks_stop_writers() {
    let s = setup();
    let dir = s.work.join(".cogit");
    let id = git(&s, &["rev-parse", "HEAD"]);
    success(s.cogit().args(["tag", "v1"]));
    success(s.cogit().arg("pack-refs"));
    let packed = dir.join("packed-refs");
    let original = fs::read(&packed).unwrap();
    let cursor = fs::read(dir.join("operations")).unwrap();
    for args in [["tag", "v1/child"], ["branch", "main/child"]] {
        failure(s.cogit().args(args));
    }
    let lock = dir.join("packed-refs.lock");
    fs::write(&lock, "busy").unwrap();
    failure(s.cogit().args(["tag", "-d", "v1"]));
    failure(s.cogit().arg("undo"));
    failure(s.cogit().arg("pack-refs"));
    assert_eq!(fs::read(&lock).unwrap(), b"busy");
    fs::remove_file(lock).unwrap();
    assert_eq!(fs::read(&packed).unwrap(), original);
    let main = dir.join("refs/heads/main");
    fs::write(&main, b"broken").unwrap();
    failure(s.cogit().args(["rev", "HEAD"]));
    fs::remove_file(main).unwrap();
    for text in [
        String::new(),
        format!("^{id}\n"),
        format!("{id} refs/heads/main\n{id} refs/heads/main\n"),
        format!("{id} refs/../config\n"),
        format!("{id} refs/heads/main\n{id} refs/heads/main/child\n"),
        format!("{id} refs/tags/v1\n^broken\n"),
    ] {
        fs::write(&packed, &text).unwrap();
        failure(s.cogit().args(["rev", "HEAD"]));
        failure(s.cogit().arg("pack-refs"));
        assert_eq!(fs::read_to_string(&packed).unwrap(), text);
    }
    assert_eq!(fs::read(dir.join("operations")).unwrap(), cursor);
    assert!(!dir.join("worktree-recovery").exists());
}

#[cfg(unix)]
#[test]
fn unsafe_auxiliary_paths_and_pending_journal_do_not_redirect_writes() {
    use std::os::unix::fs::symlink;
    let s = setup();
    let dir = s.work.join(".cogit");
    let outside = s.work.join("outside");
    fs::write(&outside, b"private\n").unwrap();
    symlink(&outside, dir.join("packed-refs")).unwrap();
    failure(s.cogit().arg("pack-refs"));
    fs::remove_file(dir.join("packed-refs")).unwrap();
    symlink(&outside, dir.join("logs/refs/heads/new")).unwrap();
    failure(s.cogit().args(["branch", "new"]));
    assert!(!dir.join("refs/heads/new").exists());
    fs::write(dir.join("worktree-recovery"), "interrupted").unwrap();
    failure(s.cogit().arg("pack-refs"));
    assert!(!dir.join("packed-refs").exists());
    assert_eq!(fs::read(&outside).unwrap(), b"private\n");
}

#[test]
fn recovery_of_published_but_unrecorded_tag_uses_effective_values_once() {
    let s = setup();
    let dir = s.work.join(".cogit");
    let cursor = dir.join("operations");
    let before = fs::read(&cursor).unwrap();
    success(s.cogit().args(["tag", "-m", "version one", "release"]));
    let after = fs::read(&cursor).unwrap();
    interrupt_before_cursor(&s, &before, &after);
    let log = dir.join("logs/refs/tags/release");
    let original = fs::read(&log).unwrap();
    success(s.git().args(["pack-refs", "--all"]));
    success(s.cogit().arg("recover"));
    assert_eq!(fs::read(cursor).unwrap(), after);
    assert_eq!(fs::read(log).unwrap(), original);
    success(s.cogit().arg("undo"));
    failure(s.cogit().args(["rev", "release"]));
}

#[test]
fn native_ambiguity_and_stale_packed_compare_and_swap_are_not_mutations() {
    let s = setup();
    let id = git(&s, &["rev-parse", "HEAD"]);
    success(s.git().args(["branch", "shared"]));
    success(s.git().args(["tag", "shared"]));
    success(s.git().args(["pack-refs", "--all"]));
    let dir = s.work.join(".cogit");
    let snapshot =
        || ["packed-refs", "logs/HEAD", "operations"].map(|name| fs::read(dir.join(name)).unwrap());
    let old = snapshot();
    failure(s.cogit().args(["rev", "shared"]));
    failure(s.cogit().args(["tag", "-d", "shared"]));
    failure(s.cogit().args(["branch", "-d", "shared"]));
    failure(s.cogit().args(["update-ref", "HEAD", &id, &"0".repeat(40)]));
    assert_eq!(old, snapshot());
    assert_eq!(
        success(s.cogit().args(["rev", "refs/tags/shared"])),
        format!("{id}\n").as_bytes()
    );
}

fn interrupt_before_cursor(s: &Sandbox, before: &[u8], after: &[u8]) {
    use sha1::{Digest, Sha1};
    let dir = s.work.join(".cogit");
    let cursor = dir.join("operations");
    let decode = |bytes: &[u8]| {
        serde_json::from_slice::<serde_json::Value>(&bytes[..bytes.len() - 20]).unwrap()
    };
    let next = decode(after);
    let id = next["undo"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .as_str()
        .unwrap();
    // Reconstitute the workspace's crash point between publishing the ref
    // and publishing the cursor, using its own immutable operation record.
    let mut record = fs::read(dir.join(format!("operation-{id}"))).unwrap();
    let offset = record
        .windows(b"{\"action\":".len())
        .position(|w| w == b"{\"action\":")
        .unwrap();
    let mut details = decode(&record[offset..]);
    details["transition"] = serde_json::json!([decode(before), next]);
    record.truncate(offset);
    serde_json::to_writer(&mut record, &details).unwrap();
    record.extend(Sha1::digest(&record));
    fs::write(dir.join("worktree-recovery"), record).unwrap();
    fs::write(cursor, before).unwrap();
}

#[test]
fn switching_and_packing_refuse_misspelled_loose_components() {
    let s = setup();
    let dir = s.work.join(".cogit");
    let heads = dir.join("refs/heads");
    success(s.cogit().args(["branch", "Group/feature"]));
    success(s.cogit().args(["switch", "topic"]));
    let tip = fs::read(heads.join("main")).unwrap();
    let before = fs::read(dir.join("HEAD")).unwrap();
    let cursor = fs::read(dir.join("operations")).unwrap();
    let insensitive = heads.join("Main").exists();
    if insensitive {
        for wrong in ["Main", "group/feature", "Group/Feature", "group/new"] {
            failure(s.cogit().args(["switch", wrong]));
            assert_eq!(fs::read(dir.join("HEAD")).unwrap(), before);
            assert_eq!(fs::read(dir.join("operations")).unwrap(), cursor);
            assert!(!dir.join("worktree-recovery").exists());
        }
    }
    // A pending bad symbolic spelling must not be made permanent by pruning.
    for wrong in ["Main", "group/feature", "Group/Feature"] {
        fs::write(dir.join("HEAD"), format!("ref: refs/heads/{wrong}\n")).unwrap();
        failure(s.cogit().arg("pack-refs"));
        assert!(!dir.join("packed-refs").exists());
        assert_eq!(fs::read(heads.join("main")).unwrap(), tip);
        assert_eq!(fs::read(heads.join("Group/feature")).unwrap(), tip);
    }
    fs::write(dir.join("HEAD"), before).unwrap();
    success(s.cogit().args(["switch", "main"]));
    success(s.cogit().arg("pack-refs"));
    assert_eq!(success(s.git().args(["rev-parse", "HEAD"])), tip);
    assert_eq!(success(s.cogit().args(["rev", "HEAD"])), tip);
}

fn fast_forward_fixture() -> Sandbox {
    let s = setup();
    success(s.cogit().args(["switch", "topic"]));
    fs::write(s.work.join("a"), b"two\n").unwrap();
    success(s.cogit().args(["save", "two"]));
    success(s.cogit().args(["switch", "main"]));
    s
}

#[test]
fn checkout_checks_reflog_identity_and_append_access_before_publication() {
    let s = fast_forward_fixture();
    let dir = s.work.join(".cogit");
    let snapshot = || {
        [
            "HEAD",
            "refs/heads/main",
            "index",
            "logs/HEAD",
            "logs/refs/heads/main",
            "operations",
        ]
        .map(|path| fs::read(dir.join(path)).unwrap())
    };
    let before = snapshot();
    let unchanged = || {
        assert_eq!(snapshot(), before);
        assert_eq!(fs::read(s.work.join("a")).unwrap(), b"one\n");
        assert!(!dir.join("worktree-recovery").exists());
    };
    for action in ["merge", "switch"] {
        failure(
            s.cogit()
                .args([action, "topic"])
                .env("GIT_COMMITTER_DATE", "invalid"),
        );
        unchanged();
    }
    let log = dir.join("logs/refs/heads/main");
    let permissions = fs::metadata(&log).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&log, readonly).unwrap();
    // Root can bypass the mode bits; exercise the same failure via a lock.
    let writable = fs::OpenOptions::new().append(true).open(&log).is_ok();
    if writable {
        fs::write(log.with_extension("lock"), "busy").unwrap();
    }
    failure(s.cogit().args(["merge", "topic"]));
    unchanged();
    // Switching only moves HEAD. The outgoing branch log need not be writable.
    success(s.cogit().args(["switch", "topic"]));
    fs::set_permissions(&log, permissions).unwrap();
    assert_eq!(fs::read(s.work.join("a")).unwrap(), b"two\n");
}

#[test]
fn partial_reflog_append_does_not_prevent_recovery_or_get_rewritten() {
    let s = fast_forward_fixture();
    let dir = s.work.join(".cogit");
    let cursor = dir.join("operations");
    let before = fs::read(&cursor).unwrap();
    success(s.cogit().args(["merge", "topic"]));
    let after = fs::read(&cursor).unwrap();
    let tip = git(&s, &["rev-parse", "HEAD"]);
    interrupt_before_cursor(&s, &before, &after);
    let log = dir.join("logs/HEAD");
    let mut partial = fs::read(&log).unwrap();
    partial.truncate(partial.len() - 5);
    fs::write(&log, &partial).unwrap();
    success(
        s.cogit()
            .arg("recover")
            .env("GIT_COMMITTER_DATE", "invalid"),
    );
    assert_eq!(fs::read(&cursor).unwrap(), after);
    assert_eq!(fs::read(&log).unwrap(), partial);
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), tip);
    assert_eq!(fs::read(s.work.join("a")).unwrap(), b"two\n");
    assert!(!dir.join("worktree-recovery").exists());
    failure(s.cogit().arg("reflog"));
    failure(s.cogit().arg("undo"));
    // An index-only change still needs no append handle or identity.
    fs::write(s.work.join("new"), "pending").unwrap();
    success(
        s.cogit()
            .args(["track", "new"])
            .env("GIT_COMMITTER_DATE", "invalid"),
    );
    assert_eq!(fs::read(log).unwrap(), partial);
}
