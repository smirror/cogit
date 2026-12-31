mod common;
use common::{failure, success, Sandbox};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const MERGE: [&str; 3] = ["merge", "--lines", "topic"];
const UNMERGED: [&str; 3] = ["ls-files", "-u", "-z"];
const ALL: [&str; 3] = ["ls-files", "--stage", "-z"];
const BASE: &[u8] = b"one\ntwo\nthree\nfour\nfive\n";
const FIRST: &[u8] = b"ONE\ntwo\nthree\nfour\nfive\n";
const LAST: &[u8] = b"one\ntwo\nthree\nfour\nFIVE\n";
const BOTH: &[u8] = b"ONE\ntwo\nthree\nfour\nFIVE\n";

type Files<'a> = &'a [(&'a str, &'a [u8])];

// Each fixture specifies complete trees. Only .sh paths are executable.
fn commit(s: &Sandbox, files: Files<'_>, message: &str) {
    for entry in fs::read_dir(&s.work).unwrap().map(Result::unwrap) {
        if entry.file_name() == ".cogit" {
            continue;
        }
        if entry.path().is_dir() {
            fs::remove_dir_all(entry.path()).unwrap();
        } else {
            fs::remove_file(entry.path()).unwrap();
        }
    }
    for (name, data) in files {
        let path = s.work.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        if name.ends_with(".sh") {
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    success(s.cogit().args(["add", "-A"]));
    success(s.cogit().args(["commit", "-m", message]));
}

fn diverge(base: Files<'_>, ours: Files<'_>, theirs: Files<'_>) -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    commit(&s, base, "base");
    success(s.cogit().args(["switch", "topic"]));
    commit(&s, theirs, "theirs");
    success(s.cogit().args(["switch", "main"]));
    commit(&s, ours, "ours");
    s
}

fn rev(s: &Sandbox, name: &str) -> String {
    String::from_utf8(success(s.git().args(["rev-parse", name])))
        .unwrap()
        .trim_end()
        .to_owned()
}

// Native Git only reads our inputs. Its worktree, index, generated objects,
// and even transient merge metadata live in a second disposable repository.
fn oracle(s: &Sandbox, conflict: bool) -> Vec<u8> {
    let g = Sandbox::new();
    let git = || {
        let mut cmd = g.git_raw();
        cmd.env(
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            s.work.join(".cogit/objects"),
        );
        cmd
    };
    success(git().args(["init", "-qb", "main"]));
    success(git().args(["reset", "--hard", &rev(s, "HEAD")]));
    let out = git()
        .args(["merge", "--no-commit", &rev(s, "topic")])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(i32::from(conflict)), "{out:?}");
    if conflict {
        let stages = success(git().args(UNMERGED));
        assert!(!stages.is_empty());
        stages
    } else {
        success(git().arg("write-tree"))
    }
}

fn snapshot(root: &Path, include_metadata: bool) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap().map(Result::unwrap) {
        if !include_metadata && entry.file_name() == ".cogit" {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            files.extend(snapshot(&path, include_metadata));
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files
}

fn refuse(s: &Sandbox, args: &[&str]) {
    let before = snapshot(&s.work, true);
    failure(s.cogit().args(args));
    assert_eq!(snapshot(&s.work, true), before);
}

fn conflict(s: &Sandbox) {
    let expected = oracle(s, true);
    let before = snapshot(&s.work, false);
    let operations = s.work.join(".cogit/operations");
    let log = fs::read(&operations).unwrap();
    failure(s.cogit().args(MERGE));
    assert!(s.work.join(".cogit/merge-state").is_file());
    assert!(!s.work.join(".cogit/worktree-recovery").exists());
    assert_eq!(snapshot(&s.work, false), before);
    assert_eq!(fs::read(operations).unwrap(), log);
    assert_eq!(success(s.git().args(UNMERGED)), expected);
    assert_eq!(success(s.cogit().args(UNMERGED)), expected);
}

fn clean(s: &Sandbox) {
    let expected = oracle(s, false);
    let parents = format!("{} {}\n", rev(s, "HEAD"), rev(s, "topic"));
    success(s.cogit().args(MERGE));
    assert_eq!(
        success(s.git().args(["rev-parse", "HEAD^{tree}"])),
        expected
    );
    assert_eq!(
        success(s.git().args(["log", "-1", "--format=%P"])),
        parents.as_bytes()
    );
    assert!(success(s.cogit().arg("status")).is_empty());
    assert!(!s.work.join(".cogit/merge-state").exists());
    assert!(!s.work.join(".cogit/worktree-recovery").exists());
}

#[test]
fn edited_moves_follow_the_source_in_both_directions_and_at_a_shared_name() {
    for (left, right) in [
        ("dir/new.sh", "old"),
        ("old", "dir/new.sh"),
        ("dir/new.sh", "dir/new.sh"),
    ] {
        let s = diverge(&[("old", BASE)], &[(left, FIRST)], &[(right, LAST)]);
        refuse(&s, &["merge", "topic"]);
        clean(&s);
        assert!(!s.work.join("old").exists());
        let path = s.work.join("dir/new.sh");
        assert_eq!(fs::read(&path).unwrap(), BOTH);
        assert_ne!(fs::metadata(path).unwrap().permissions().mode() & 0o100, 0);
    }
}

#[test]
fn exact_binary_moves_combine_mode_and_content_but_replay_stays_path_only() {
    let s = diverge(
        &[("raw", b"\0old"), ("data", b"\xff")],
        &[("new.sh", b"\0old"), ("data", b"\xfe")],
        &[("raw", b"\0new"), ("target", b"\xff")],
    );
    failure(s.cogit().args(["cherry-pick", "topic"]));
    success(s.cogit().args(["cherry-pick", "--abort"]));
    clean(&s);
    assert_eq!(fs::read(s.work.join("new.sh")).unwrap(), b"\0new");
    assert_eq!(fs::read(s.work.join("target")).unwrap(), b"\xfe");
}

#[test]
fn different_names_keep_three_paths_and_an_undoable_resolution() {
    let s = diverge(&[("old", BASE)], &[("left.sh", FIRST)], &[("right", LAST)]);
    let before = snapshot(&s.work, false);
    let original = success(s.git().args(ALL));
    let ours = rev(&s, "HEAD");
    conflict(&s);
    assert_eq!(success(s.git().args(["show", ":2:left.sh"])), BOTH);
    assert_eq!(success(s.git().args(["show", ":3:right"])), BOTH);
    success(s.cogit().args(["resolve", "left.sh", "--take", "delete"]));
    refuse(&s, &["merge", "--continue"]);
    success(s.cogit().args(["merge", "--abort"]));
    assert_eq!(success(s.git().args(ALL)), original);
    assert_eq!(snapshot(&s.work, false), before);
    conflict(&s);
    for (name, side) in [
        ("left.sh", "delete"),
        ("old", "delete"),
        ("right", "theirs"),
    ] {
        success(s.cogit().args(["resolve", name, "--take", side]));
    }
    let tree = success(s.git().arg("write-tree"));
    success(s.cogit().args(["merge", "--continue"]));
    assert_eq!(success(s.git().args(["rev-parse", "HEAD^{tree}"])), tree);
    assert_eq!(fs::read(s.work.join("right")).unwrap(), BOTH);
    assert!(!s.work.join("left.sh").exists());
    success(s.cogit().arg("undo"));
    assert_eq!(rev(&s, "HEAD"), ours);
    assert_eq!(snapshot(&s.work, false), before);
    assert_eq!(success(s.git().args(ALL)), original);
    success(s.cogit().arg("redo"));
    assert_eq!(success(s.git().args(["rev-parse", "HEAD^{tree}"])), tree);
}

#[test]
fn overlapping_dual_moves_preserve_both_versions_instead_of_writing_markers() {
    let other = b"One\ntwo\nthree\nfour\nfive\n";
    for right in ["left", "right"] {
        let s = diverge(&[("old", BASE)], &[("left", FIRST)], &[(right, other)]);
        if right == "left" {
            conflict(&s);
        } else {
            // Git installs a marker blob at both destinations for this case.
            // Preserve the two original versions for explicit resolution.
            failure(s.cogit().args(MERGE));
            assert_eq!(success(s.git().args(["show", ":1:old"])), BASE);
        }
        assert_eq!(success(s.git().args(["show", ":2:left"])), FIRST);
        assert_eq!(
            success(s.git().args(["show", &format!(":3:{right}")])),
            other
        );
        success(s.cogit().args(["merge", "--abort"]));
    }
}

#[test]
fn rename_delete_and_overlaps_stop_only_at_destinations_and_recheck_late_files() {
    let s = diverge(
        &[("a", b"aaa"), ("b", b"bbb"), ("old", BASE)],
        &[("local", b"aaa"), ("old", FIRST)],
        &[
            ("remote", b"bbb"),
            ("new", b"One\ntwo\nthree\nfour\nfive\n"),
        ],
    );
    fs::write(s.work.join("new"), b"untracked").unwrap();
    refuse(&s, &MERGE);
    fs::remove_file(s.work.join("new")).unwrap();
    conflict(&s);
    assert_eq!(success(s.git().args(["show", ":1:new"])), BASE);
    for (path, side) in [("local", "delete"), ("remote", "theirs"), ("new", "ours")] {
        success(s.cogit().args(["resolve", path, "--take", side]));
    }
    fs::write(s.work.join("remote"), b"late").unwrap();
    failure(s.cogit().args(["merge", "--continue"]));
    assert_eq!(fs::read(s.work.join("remote")).unwrap(), b"late");
    assert!(!s.work.join(".cogit/worktree-recovery").exists());
    fs::remove_file(s.work.join("remote")).unwrap();
    success(s.cogit().args(["merge", "--continue"]));
    assert_eq!(fs::read(s.work.join("new")).unwrap(), FIRST);
    assert_eq!(fs::read(s.work.join("remote")).unwrap(), b"bbb");
    assert!(!s.work.join("local").exists());
    assert!(success(s.cogit().arg("status")).is_empty());
}

#[test]
fn collisions_reject_before_creating_objects_or_publishing_a_session() {
    for (ours, theirs) in [
        ("dest", "dest"),
        ("dest", "dest/child"),
        ("dest/child", "dest"),
    ] {
        let s = diverge(
            &[("old", BASE)],
            &[(ours, BASE)],
            &[("old", FIRST), (theirs, b"addition")],
        );
        refuse(&s, &MERGE);
    }
    // A split rename would need stage 1 at a parent of stage 2. Reject it
    // even though the two content edits would have produced a clean blob.
    let s = diverge(&[("old", BASE)], &[("old/left", FIRST)], &[("right", LAST)]);
    refuse(&s, &MERGE);
    let s = diverge(
        &[("a", b"aaa"), ("b", b"bbb")],
        &[("dest", b"aaa"), ("b", b"bbb")],
        &[("a", b"aaa"), ("dest", b"bbb")],
    );
    refuse(&s, &MERGE);
}

#[test]
fn ambiguous_exact_groups_similarity_ties_and_edited_binary_stay_path_only() {
    let s = diverge(
        &[
            ("a", b"same"),
            ("b", b"same"),
            ("c", BASE),
            ("d", b"\0binary"),
        ],
        &[
            ("copy", b"same"),
            ("one", FIRST),
            ("two", b"TWO\ntwo\nthree\nfour\nfive\n"),
            ("raw", b"\0binarY"),
        ],
        &[
            ("a", b"edit"),
            ("b", b"other edit"),
            ("c", LAST),
            ("d", b"\0Binary"),
        ],
    );
    // Deliberately compare with path-only Git, not its rename tie breaking.
    let git = |args: &[&str]| {
        success(
            s.git()
                .env("GIT_INDEX_FILE", s.work.join(".cogit/path-index"))
                .args(args),
        )
    };
    git(&["read-tree", "-i", "-m", "HEAD^", "HEAD", "topic"]);
    let expected = git(&ALL);
    failure(s.cogit().args(MERGE));
    assert_eq!(success(s.git().args(ALL)), expected);
    success(s.cogit().args(["merge", "--abort"]));
}

#[test]
fn over_the_similarity_budget_only_exact_moves_follow_edits() {
    let names: Vec<_> = (0..100)
        .map(|i| (format!("src{i}"), format!("dst{i}")))
        .collect();
    let mut base = vec![("old", BASE), ("a", b"exact")];
    let mut ours = vec![("new", FIRST), ("b", b"exact")];
    let mut theirs = vec![("old", LAST), ("a", b"modified")];
    for (src, dst) in &names {
        base.push((src, b"removed"));
        ours.push((dst, b"added"));
        theirs.push((src, b"removed"));
    }
    let s = diverge(&base, &ours, &theirs);
    failure(s.cogit().args(MERGE));
    assert_eq!(success(s.git().args(["show", ":b"])), b"modified");
    assert_eq!(success(s.git().args(["show", ":new"])), FIRST);
    assert_eq!(success(s.git().args(["show", ":1:old"])), BASE);
    assert_eq!(success(s.git().args(["show", ":3:old"])), LAST);
    success(s.cogit().args(["merge", "--abort"]));
}

#[test]
fn an_empty_addition_does_not_inherit_an_unrelated_edit() {
    let s = diverge(&[("old", b"")], &[("new", b"")], &[("old", b"edited\n")]);
    let head = rev(&s, "HEAD");
    assert_eq!(
        success(
            s.cogit()
                .args(["diff", "-M", "--name-status", &rev(&s, "HEAD^")])
        ),
        b"R100\told\tnew\n"
    );
    failure(s.cogit().args(MERGE));
    assert_eq!(rev(&s, "HEAD"), head);
    assert_eq!(fs::read(s.work.join("new")).unwrap(), b"");
    let stages = String::from_utf8(success(s.git().args(["ls-files", "-u"]))).unwrap();
    assert_eq!(stages.lines().count(), 2);
    assert!(stages.contains(" 1\told\n") && stages.contains(" 3\told\n"));
}
