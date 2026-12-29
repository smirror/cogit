mod common;

use cogit::repository::Repository;
use common::{failure, interrupt_before_cursor, success, success_with_input, Sandbox};
use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Barrier;

fn git(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args)))
        .unwrap()
        .trim_end()
        .to_owned()
}

fn cogit(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.cogit().args(args)))
        .unwrap()
        .trim_end()
        .to_owned()
}

fn stack(s: &Sandbox) -> String {
    fs::read_to_string(s.work.join(".cogit/reftable/tables.list")).unwrap()
}

fn save(s: &Sandbox, message: &str) -> String {
    fs::write(s.work.join("a"), message).unwrap();
    cogit(s, &["save", message])
}

fn setup() -> (Sandbox, String) {
    let s = Sandbox::new();
    cogit(&s, &["init", "--ref-format=reftable"]);
    assert_eq!(git(&s, &["rev-parse", "--show-ref-format"]), "reftable");
    assert_eq!(git(&s, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    fs::write(s.work.join("a"), "first").unwrap();
    cogit(&s, &["track", "a"]);
    let id = save(&s, "first");
    assert_eq!(git(&s, &["show-ref"]), format!("{id} refs/heads/main"));
    (s, id)
}

fn verify(s: &Sandbox) {
    git(s, &["refs", "verify"]);
    let dir = s.work.join(".cogit");
    assert_eq!(
        fs::read(dir.join("HEAD")).unwrap(),
        b"ref: refs/heads/.invalid\n"
    );
    assert_eq!(
        fs::read(dir.join("refs/heads")).unwrap(),
        b"this repository uses the reftable format\n"
    );
    for path in [
        "logs",
        "packed-refs",
        "refs/tags",
        "HEAD.lock",
        "reftable/tables.list.lock",
    ] {
        assert!(
            !dir.join(path).exists(),
            "unexpected files-backend or lock path {path}"
        );
    }
}

#[test]
fn save_switch_rename_undo_recover_and_compact_preserve_git_visible_history() {
    let (s, first) = setup();
    let second = save(&s, "second");
    assert_eq!(git(&s, &["rev-parse", "HEAD@{1}"]), first);
    assert_eq!(cogit(&s, &["rev-parse", "main@{1}"]), first);
    let cursor = s.work.join(".cogit/operations");
    let before = fs::read(&cursor).unwrap();
    cogit(&s, &["branch", "-m", "main", "renamed"]);
    let after = fs::read(&cursor).unwrap();
    assert_eq!(git(&s, &["symbolic-ref", "HEAD"]), "refs/heads/renamed");
    assert_eq!(git(&s, &["rev-parse", "renamed@{2}"]), first);
    let refs = git(&s, &["show-ref"]);
    let logs = git(&s, &["reflog", "--format=%H %gs"]);
    assert!(stack(&s).lines().count() >= 4);
    cogit(&s, &["pack-refs", "--all"]);
    assert_eq!(stack(&s).lines().count(), 1);
    assert_eq!(git(&s, &["show-ref"]), refs);
    assert_eq!(git(&s, &["reflog", "--format=%H %gs"]), logs);
    interrupt_before_cursor(&s, &before, &after);
    failure(s.cogit().arg("undo"));
    cogit(&s, &["recover"]);
    assert_eq!(fs::read(cursor).unwrap(), after);
    assert_eq!(git(&s, &["reflog", "--format=%H %gs"]), logs);
    let preview = cogit(&s, &["undo", "--preview"]);
    assert_eq!(cogit(&s, &["undo"]), preview);
    assert_eq!(git(&s, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    cogit(&s, &["redo"]);
    cogit(&s, &["branch", "topic"]);
    cogit(&s, &["switch", "topic"]);
    let third = save(&s, "third");
    cogit(&s, &["switch", "renamed"]);
    assert_eq!(fs::read(s.work.join("a")).unwrap(), b"second");
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), second);
    assert_eq!(git(&s, &["rev-parse", "HEAD@{1}"]), third);
    cogit(&s, &["tag", "-a", "v1", "-m", "release"]);
    assert!(git(&s, &["show-ref", "-d"]).contains(&format!("{second} refs/tags/v1^{{}}")));
    cogit(&s, &["tag", "-d", "v1"]);
    cogit(&s, &["mv", "a", "moved"]);
    cogit(&s, &["undo"]);
    cogit(&s, &["check"]);
    verify(&s);
}

#[test]
fn git_created_indexed_tables_and_native_reflogs_round_trip_both_directions() {
    let s = Sandbox::new();
    success(
        s.git()
            .args(["init", "--ref-format=reftable", "-b", "main"]),
    );
    git(&s, &["commit", "--allow-empty", "-m", "native"]);
    let first = git(&s, &["rev-parse", "HEAD"]);
    git(&s, &["commit", "--allow-empty", "-m", "next"]);
    let second = git(&s, &["rev-parse", "HEAD"]);
    git(&s, &["tag", "-a", "v1", "-m", "tag"]);
    let commands: String = (0..1100)
        .map(|i| format!("create refs/heads/number-{i:04} {second}\n"))
        .collect();
    success_with_input(
        s.git().args(["update-ref", "--stdin", "-m", "batch"]),
        commands.as_bytes(),
    );
    git(&s, &["pack-refs", "--all"]);
    assert_eq!(cogit(&s, &["branch"]).lines().count(), 1101);
    assert_eq!(cogit(&s, &["rev", "v1^{}"]), second);
    assert!(cogit(&s, &["reflog", "number-0900"]).contains("batch"));
    assert!(cogit(&s, &["reflog"]).contains("commit (initial): native"));
    let refs = git(&s, &["show-ref", "-d"]);
    assert_eq!(cogit(&s, &["show-ref"]), git(&s, &["show-ref"]));
    cogit(&s, &["pack-refs"]);
    assert_eq!(git(&s, &["show-ref", "-d"]), refs);
    assert_eq!(git(&s, &["rev-parse", "number-1099"]), second);
    assert_eq!(git(&s, &["reflog", "--format=%gs", "number-0900"]), "batch");
    git(
        &s,
        &["update-ref", "-m", "git movement", "HEAD", &first, &second],
    );
    assert_eq!(cogit(&s, &["rev", "HEAD@{1}"]), second);
    assert!(cogit(&s, &["reflog"]).contains("git movement"));
    cogit(&s, &["update-ref", "refs/heads/main", &second, &first]);
    assert_eq!(git(&s, &["rev-parse", "HEAD@{1}"]), first);
    git(&s, &["update-ref", "-d", "refs/heads/number-0010"]);
    git(&s, &["pack-refs", "--all"]);
    assert!(!cogit(&s, &["branch"]).contains("number-0010"));
    verify(&s);
}

#[test]
fn ref_and_log_tombstones_mask_older_tables_and_do_not_resurrect() {
    let (s, first) = setup();
    let second = save(&s, "second");
    let third = save(&s, "third");
    cogit(&s, &["branch", "gone"]);
    cogit(&s, &["pack-refs"]);
    cogit(&s, &["branch", "-d", "gone"]);
    assert!(!s
        .git()
        .args(["reflog", "exists", "refs/heads/gone"])
        .status()
        .unwrap()
        .success());
    failure(s.git().args(["show-ref", "--verify", "refs/heads/gone"]));
    cogit(&s, &["reflog", "delete", "HEAD@{1}"]);
    failure(s.cogit().args(["reflog", "delete", "HEAD@{2}"]));
    assert_eq!(stack(&s).lines().count(), 3);
    for _ in 0..2 {
        assert_eq!(
            git(&s, &["reflog", "--format=%H"]),
            format!("{third}\n{first}")
        );
        assert_eq!(git(&s, &["rev-parse", "main@{1}"]), second);
        assert_eq!(cogit(&s, &["rev", "HEAD@{1}"]), first);
        assert_eq!(cogit(&s, &["branch"]), "* main");
        verify(&s);
        cogit(&s, &["pack-refs"]);
    }
    cogit(&s, &["branch", "gone"]);
    assert_eq!(git(&s, &["reflog", "--format=%H", "gone"]), third);
    git(&s, &["reflog", "delete", "main@{1}"]);
    assert_eq!(cogit(&s, &["rev", "main@{1}"]), first);
    cogit(&s, &["pack-refs"]);
    assert_eq!(git(&s, &["rev-parse", "main@{1}"]), first);
}

#[test]
fn symbolic_chain_stale_same_id_target_and_detached_head() {
    let (s, first) = setup();
    let second = save(&s, "second");
    let repo = Repository::discover(&s.work).unwrap();
    let stale = repo.resolve_ref("HEAD").unwrap();
    git(&s, &["branch", "same"]);
    git(&s, &["symbolic-ref", "HEAD", "refs/heads/same"]);
    assert!(repo
        .update_resolved(&stale, first.parse().unwrap())
        .is_err());
    assert_eq!(cogit(&s, &["symbolic-ref", "HEAD"]), "refs/heads/same");
    cogit(&s, &["symbolic-ref", "refs/aliases/x", "refs/heads/main"]);
    assert_eq!(
        git(&s, &["symbolic-ref", "refs/aliases/x"]),
        "refs/heads/main"
    );
    failure(
        s.cogit()
            .args(["symbolic-ref", "refs/heads/main", "refs/aliases/x"]),
    );
    failure(s.cogit().args(["symbolic-ref", "HEAD", "refs/../escape"]));
    cogit(&s, &["update-ref", "refs/aliases/x", &first, &second]);
    assert_eq!(git(&s, &["rev-parse", "main"]), first);
    failure(
        s.cogit()
            .args(["update-ref", "-d", "refs/aliases/x", &second]),
    );
    cogit(&s, &["update-ref", "-d", "refs/aliases/x", &first]);
    cogit(&s, &["update-ref", "--no-deref", "HEAD", &first, &second]);
    failure(s.git().args(["symbolic-ref", "HEAD"]));
    assert_eq!(git(&s, &["rev-parse", "same"]), second);
    git(&s, &["update-ref", "--no-deref", "HEAD", &second, &first]);
    assert_eq!(cogit(&s, &["rev", "HEAD"]), second);
    cogit(&s, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    verify(&s);
}

#[test]
fn stack_lock_and_compare_and_swap_exclude_other_writers() {
    let (s, first) = setup();
    let second = save(&s, "second");
    let dir = s.work.join(".cogit/reftable");
    let lock = dir.join("tables.list.lock");
    let original = stack(&s);
    fs::write(&lock, "foreign").unwrap();
    for args in [
        &["branch", "locked"][..],
        &["undo"],
        &["pack-refs"],
        &["reflog", "delete", "HEAD@{0}"],
        &["update-ref", "HEAD", &first, &second],
    ] {
        failure(s.cogit().args(args));
        assert_eq!(stack(&s), original);
        assert_eq!(fs::read(&lock).unwrap(), b"foreign");
    }
    fs::remove_file(lock).unwrap();
    let table_lock = dir.join(format!("{}.lock", original.lines().next().unwrap()));
    fs::write(&table_lock, b"native compaction").unwrap();
    failure(s.cogit().arg("pack-refs"));
    assert_eq!(stack(&s), original);
    fs::remove_file(table_lock).unwrap();
    let barrier = Barrier::new(2);
    let repo = Repository::discover(&s.work).unwrap();
    let race = |id: &str| {
        barrier.wait();
        repo.update_ref("refs/heads/race", id.parse().unwrap(), None)
            .is_ok()
    };
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| race(&first));
        let b = scope.spawn(|| race(&second));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(a, b);
    assert_eq!(
        git(&s, &["reflog", "--format=%H", "race"]),
        if a { first } else { second }
    );
    verify(&s);
}

#[test]
fn corruption_missing_tables_symlinks_and_migration_fail_closed() {
    let (s, first) = setup();
    let dir = s.work.join(".cogit/reftable");
    let list = dir.join("tables.list");
    let original = stack(&s);
    let name = original.lines().next_back().unwrap();
    let table = dir.join(name);
    let bytes = fs::read(&table).unwrap();
    for bad in [
        String::new(),
        format!("{original}{name}\n"),
        format!("../{name}\n"),
        original.trim_end().to_owned(),
        format!("{original}0x000000000003-0x000000000003-12345678.ref\n"),
    ] {
        fs::write(&list, &bad).unwrap();
        failure(s.cogit().args(["rev", "HEAD"]));
        failure(s.cogit().arg("pack-refs"));
        assert_eq!(stack(&s), bad);
    }
    fs::write(&list, &original).unwrap();
    for pos in [0, 4, 24, 25, 28, bytes.len() - 1] {
        let mut corrupt = bytes.clone();
        corrupt[pos] ^= 0xff;
        fs::write(&table, &corrupt).unwrap();
        failure(s.cogit().args(["rev", "HEAD"]));
        failure(s.cogit().args(["branch", "bad"]));
        assert_eq!(stack(&s), original);
    }
    // A valid footer does not make an incomplete compressed log valid.
    let mut truncated = bytes.clone();
    truncated.remove(bytes.len() - 69);
    fs::write(&table, &truncated).unwrap();
    failure(s.cogit().arg("pack-refs"));
    assert_eq!(stack(&s), original);
    let orphan = dir.join("0x000000000003-0x000000000003-abc12345.ref");
    fs::write(&orphan, &bytes).unwrap();
    fs::remove_file(&table).unwrap();
    symlink(&orphan, &table).unwrap();
    failure(s.cogit().arg("pack-refs"));
    fs::remove_file(&table).unwrap();
    fs::write(&table, &bytes).unwrap();
    fs::write(&orphan, b"crash before publication").unwrap();
    cogit(&s, &["init"]);
    assert_eq!(cogit(&s, &["rev", "HEAD"]), first);
    for args in [
        &["gc"][..],
        &["gc", "--apply"],
        &["reflog", "expire", "HEAD", "--expire=9999999999", "--apply"],
        &["init", "--ref-format=files"],
    ] {
        failure(s.cogit().args(args));
        assert_eq!(stack(&s), original);
    }
    cogit(&s, &["pack-refs"]);
    assert_eq!(fs::read(orphan).unwrap(), b"crash before publication");
    verify(&s);
    fs::write(
        s.work.join(".cogit/config"),
        "[core]\nrepositoryformatversion=0\n",
    )
    .unwrap();
    failure(s.cogit().arg("init"));
    failure(s.cogit().arg("branch"));
    let files = Sandbox::new();
    cogit(&files, &["init", "--ref-format=files"]);
    failure(files.cogit().args(["init", "--ref-format=reftable"]));
    assert!(!files.work.join(".cogit/reftable").exists());
}

#[test]
fn unborn_rewrites_backups_and_native_pseudorefs_survive_compaction() {
    let (s, first) = setup();
    cogit(&s, &["unsave"]);
    failure(s.git().args(["rev-parse", "--verify", "HEAD"]));
    assert_eq!(git(&s, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    let backup = format!("refs/cogit/backup/{first}");
    assert_eq!(git(&s, &["rev-parse", &backup]), first);
    cogit(&s, &["pack-refs"]);
    cogit(&s, &["undo"]);
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), first);
    let next = save(&s, "again");
    git(&s, &["reset", "--soft", &first]);
    assert_eq!(cogit(&s, &["rev", "HEAD"]), first);
    assert_eq!(cogit(&s, &["show-ref"]), git(&s, &["show-ref"]));
    cogit(&s, &["pack-refs"]);
    assert_eq!(git(&s, &["rev-parse", "ORIG_HEAD"]), next);
    verify(&s);
}
