mod common;

use cogit::repository::Repository;
use common::{failure, success, success_with_input, Sandbox};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap().trim_end().to_owned()
}

fn snapshot(s: &Sandbox) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut dirs = vec![s.work.clone()];
    while let Some(dir) = dirs.pop() {
        for item in fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            if item.file_type().unwrap().is_dir() {
                dirs.push(item.path());
            } else {
                files.insert(item.path(), fs::read(item.path()).unwrap());
            }
        }
    }
    files
}

// Two movements through a discarded commit in the same second. Its new
// side and then its old side are each sufficient for unreachable expiry.
fn fixture() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let tree = text(success_with_input(s.git().arg("mktree"), b""));
    let blob = text(success_with_input(
        s.git().args(["hash-object", "-w", "--stdin"]),
        b"side\n",
    ));
    let side = text(success_with_input(
        s.git().arg("mktree"),
        format!("100644 blob {blob}\tfile\n").as_bytes(),
    ));
    let root = text(success(s.git().args(["commit-tree", &tree, "-m", "root"])));
    let child = |msg| {
        text(success(s.git().args([
            "commit-tree",
            if msg == "side" { &side } else { &tree },
            "-p",
            &root,
            "-m",
            msg,
        ])))
    };
    for (second, message, id) in [
        (0, "root", &root),
        (1, "side", &child("side")),
        (1, "back", &root),
        (2, "tip", &child("tip")),
    ] {
        success(
            s.git()
                .args(["update-ref", "-m", message, "HEAD", id])
                .env("GIT_COMMITTER_DATE", format!("@110000000{second} -0330")),
        );
    }
    s
}

fn matches_git(s: &Sandbox, spec: &str) {
    assert_eq!(
        success(s.cogit().args(["rev-parse", spec])),
        success(s.git().args(["rev-parse", "--verify", spec])),
        "{spec}"
    );
}

#[test]
fn numeric_selectors_follow_movements_not_time_or_parents_without_writing() {
    let s = fixture();
    success(s.cogit().args(["switch", "topic/x"]));
    success(s.cogit().args(["switch", "main"]));
    success(s.cogit().arg("pack-refs"));
    let before = snapshot(&s);
    for (name, len) in [
        ("HEAD", 6),
        ("main", 4),
        ("refs/heads/main", 4),
        ("topic/x", 1),
    ] {
        for i in 0..len {
            matches_git(&s, &format!("{name}@{{{i}}}"));
        }
        let missing = format!("{name}@{{{len}}}");
        failure(s.cogit().args(["rev", &missing]));
        failure(s.git().args(["rev-parse", "--verify", &missing]));
    }
    matches_git(&s, "HEAD@{03}^{commit}");
    let id = text(success(s.git().args(["rev-parse", "main@{2}"])));
    for args in [
        &["show"][..],
        &["log", "--oneline"],
        &["ls-tree"],
        &["diff"],
        &["cat-file", "-p"],
        &["merge-base", "HEAD"],
    ] {
        let expected = success(s.cogit().args(args).arg(&id));
        assert!(!expected.is_empty());
        assert_eq!(success(s.cogit().args(args).arg("main@{2}")), expected);
    }
    for spec in [
        "HEAD@{}",
        "@{1}",
        "main@{-1}",
        "HEAD@{+1}",
        "main@{now}",
        "HEAD@{0}extra",
        "main@{1}@{1}",
        "HEAD@{18446744073709551616}",
        "missing@{0}",
        "../HEAD@{0}",
    ] {
        failure(s.cogit().args(["rev", spec]));
    }
    assert_eq!(snapshot(&s), before);
    for name in ["expire", "help"] {
        success(s.cogit().args(["branch", name]));
        assert!(text(success(s.cogit().args(["reflog", name]))).contains(&format!("{name}@{{0}}")));
    }
}

#[test]
fn one_log_exact_preview_and_survivors_match_native_cutoff_and_reachability() {
    for (name, age, unreachable, tagged, removed) in [
        ("HEAD", 0, 0, false, vec![]),
        ("main", 1, 1, false, vec![3]),
        ("main", 1, 2, false, vec![3, 2, 1]),
        ("HEAD", 2, 2, false, vec![3, 2, 1]),
        ("HEAD", 0, 2, false, vec![2, 1]),
        ("HEAD", 0, 2, true, vec![]),
        ("main", 0, 2, true, vec![2, 1]),
        ("HEAD", 3, 0, false, vec![3, 2, 1, 0]),
    ] {
        let s = fixture();
        if tagged {
            success(
                s.git()
                    .args(["tag", "-a", "retained", "-m", "save", "main@{2}"]),
            );
            success(s.git().args(["pack-refs", "--all"]));
        }
        let full = if name == "HEAD" {
            "HEAD"
        } else {
            "refs/heads/main"
        };
        let path = s.work.join(".cogit/logs").join(full);
        let mut expected = snapshot(&s);
        let all = format!("--expire=@110000000{age}");
        let lost = format!("--expire-unreachable=@110000000{unreachable}");
        let args = ["reflog", "expire", name, &all, &lost];
        let dry = text(success(s.cogit().args(args).arg("--dry-run")));
        assert_eq!(dry, text(success(s.cogit().args(args))));
        assert_eq!(snapshot(&s), expected);
        let log = fs::read_to_string(&path).unwrap();
        let mut lines = dry.lines().skip(1);
        for i in removed {
            let line = log.lines().rev().nth(i).unwrap();
            let (meta, msg) = line.split_once('\t').unwrap();
            let time = meta.rsplit(' ').nth(1).unwrap();
            let reason = if time.parse::<u64>().unwrap() < 1100000000 + age {
                "age"
            } else {
                "unreachable"
            };
            assert_eq!(
                lines.next().unwrap(),
                format!(
                    "expire {name}@{{{i}}} {} {time} {reason}\t{msg}",
                    &meta[..81]
                )
            );
        }
        assert!(lines.next().is_none());
        // Have Git compute the actual bytes, then restore the original input.
        success(s.git().args(["reflog", "expire", &all, &lost, full]));
        expected.insert(path.clone(), fs::read(&path).unwrap());
        fs::write(&path, log).unwrap();
        let report = text(success(s.cogit().args(args).arg("--apply")));
        assert_eq!(report, dry.replace("dry-run", "apply"));
        assert_eq!(snapshot(&s), expected);
        matches_git(&s, &format!("{name}@{{0}}"));
        if age == 1 && unreachable == 1 {
            // Native selectors include the non-null old side of the first survivor.
            matches_git(&s, "main@{3}");
        }
    }
}

const EXPIRE: [&str; 4] = ["reflog", "expire", "HEAD", "--expire=1100000003"];
fn refused(s: &Sandbox) {
    let before = snapshot(s);
    failure(s.cogit().args(EXPIRE));
    failure(s.cogit().args(EXPIRE).arg("--apply"));
    assert_eq!(snapshot(s), before);
}

#[test]
fn no_implicit_expiry_or_replacement_on_contention_or_unrecognized_state() {
    let s = fixture();
    let repo = Repository::discover(&s.work).unwrap();
    let before = snapshot(&s);
    for args in [
        &["HEAD"][..],
        &["HEAD", "--apply"],
        &["--expire=1", "--apply"],
        &["HEAD", "--expire=now"],
        &["HEAD", "--expire=-1"],
        &["HEAD", "--expire=99999999999999999999"],
        &["HEAD", "--expire=1", "--apply", "--dry-run"],
        &["main", "HEAD", "--expire=1", "--apply"],
        &["../HEAD", "--expire=1", "--apply"],
        &["missing", "--expire=1", "--apply"],
    ] {
        failure(s.cogit().args(["reflog", "expire"]).args(args));
    }
    assert_eq!(snapshot(&s), before);
    for name in [
        "index.lock",
        "HEAD.lock",
        "refs/heads/main.lock",
        "packed-refs.lock",
        "logs/HEAD.lock",
        "worktree-recovery",
        "merge-state",
        "replay-state",
        "sparse-transition",
        "future-record",
        "operations",
        "logs/refs/heads/bad",
    ] {
        let path = repo.git_dir().join(name);
        fs::write(&path, b"other writer").unwrap();
        if matches!(
            name,
            "HEAD.lock" | "logs/HEAD.lock" | "refs/heads/main.lock"
        ) {
            failure(s.cogit().args(["rev", "HEAD@{1}"]));
        }
        refused(&s);
        fs::remove_file(path).unwrap();
    }
    let guard = cogit::gc::shared_guard(&repo).unwrap();
    refused(&s);
    drop(guard);
    let guard = cogit::workspace::guard(&repo, false).unwrap();
    refused(&s);
    drop(guard);
    assert_eq!(snapshot(&s), before);
}

#[test]
fn missing_corrupt_or_unsafe_logs_and_missing_commits_are_not_shorter_histories() {
    let s = fixture();
    let path = s.work.join(".cogit/logs/HEAD");
    let original = fs::read_to_string(&path).unwrap();
    let outside = s.work.join("copy");
    fs::rename(&path, &outside).unwrap();
    refused(&s);
    failure(s.cogit().args(["rev", "HEAD@{1}"]));
    symlink(&outside, &path).unwrap();
    refused(&s);
    fs::remove_file(&path).unwrap();
    fs::hard_link(&outside, &path).unwrap();
    refused(&s);
    fs::remove_file(&path).unwrap();
    for bad in [
        original.trim_end().to_owned(),
        original.replacen("1100000000", "-1", 1),
        original.replacen("-0330", "+0060", 1),
        original.replacen("root", "bad\0message", 1),
        format!("bad\n{original}"),
    ] {
        fs::write(&path, bad).unwrap();
        failure(s.cogit().args(["rev", "HEAD@{0}"]));
        failure(s.cogit().arg("reflog"));
        refused(&s);
    }
    fs::write(&path, original).unwrap();
    let side = text(success(s.git().args(["rev-parse", "HEAD@{2}"])));
    fs::remove_file(
        s.work
            .join(".cogit/objects")
            .join(&side[..2])
            .join(&side[2..]),
    )
    .unwrap();
    failure(s.cogit().args(["log", "HEAD@{2}"]));
    refused(&s);
}

#[test]
fn a_fresh_plan_preserves_raw_survivors_including_clock_skew_and_no_message() {
    let s = fixture();
    let log = s.work.join(".cogit/logs/HEAD");
    let original = fs::read_to_string(&log).unwrap();
    let preview = text(success(s.cogit().args([
        "reflog",
        "expire",
        "HEAD",
        "--expire-unreachable=1100000002",
    ])));
    assert!(preview.contains("2 of 4"));
    success(s.git().args(["branch", "saved", "HEAD@{2}"]));
    let apply = text(success(s.cogit().args([
        "reflog",
        "expire",
        "HEAD",
        "--expire-unreachable=1100000002",
        "--apply",
    ])));
    assert!(apply.contains("0 of 4"));
    assert_eq!(fs::read_to_string(&log).unwrap(), original);
    // The first and third lines survive, with a gap. Do not infer a prefix
    // from timestamps, rewrite the old IDs or add a tab to a native record.
    let skew = original
        .replace("1100000000", "1100000002")
        .replace("1100000001 -0330\tback", "1100000002 -0330")
        .replace("1100000002 -0330\ttip", "1100000001 -0330\ttip");
    fs::write(&log, &skew).unwrap();
    success(
        s.cogit()
            .args(["reflog", "expire", "HEAD", "--expire=1100000002", "--apply"]),
    );
    assert_eq!(
        fs::read_to_string(log).unwrap(),
        skew.split_inclusive('\n').step_by(2).collect::<String>()
    );
    matches_git(&s, "HEAD@{0}");
    matches_git(&s, "HEAD@{1}");
}

#[test]
fn gc_after_expiring_both_logs_preserves_backups_shelf_and_both_cursor_stacks() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let file = s.work.join("file");
    fs::write(&file, b"original\n").unwrap();
    success(s.cogit().args(["track", "file"]));
    let old = text(success(s.cogit().args(["save", "initial"])));
    fs::write(&file, b"base\n").unwrap();
    success(s.cogit().args(["amend", "replace"]));
    fs::write(&file, b"shelf\n").unwrap();
    success(s.cogit().arg("shelve"));
    fs::write(&file, b"redo only\n").unwrap();
    success(s.cogit().args(["pick", "file"]));
    success(s.cogit().arg("undo"));
    fs::write(&file, b"base\n").unwrap();
    let cursor = s.work.join(".cogit/operations");
    let before = fs::read(&cursor).unwrap();
    for name in ["HEAD", "main"] {
        success(
            s.cogit()
                .args(["reflog", "expire", name, "--expire=1100000000", "--apply"]),
        );
        assert!(success(s.cogit().args(["reflog", name])).is_empty());
    }
    success(s.cogit().args(["gc", "--apply"]));
    assert_eq!(fs::read(cursor).unwrap(), before);
    assert_eq!(
        success(
            s.git()
                .args(["show", &format!("refs/cogit/backup/{old}:file")])
        ),
        b"original\n"
    );
    success(s.cogit().arg("redo"));
    assert_eq!(success(s.git().args(["show", ":file"])), b"redo only\n");
    success(s.cogit().arg("undo"));
    success(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(&file).unwrap(), b"shelf\n");
    success(s.cogit().arg("undo"));
    assert_eq!(fs::read(&file).unwrap(), b"base\n");
    success(s.cogit().arg("redo"));
    assert_eq!(fs::read(file).unwrap(), b"shelf\n");
}
