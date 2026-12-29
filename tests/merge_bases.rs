mod common;
use common::{failure, success, success_with_input, Sandbox};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const MERGE: [&str; 3] = ["merge", "--lines", "topic"];
const STATE: &str = ".cogit/merge-state";
const BOTH: &str = "ONE\ntwo\nthree\nfour\nFIVE\n";

fn init() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    s
}

fn string(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap().trim_end().to_owned()
}

fn git(s: &Sandbox, args: &[&str]) -> String {
    string(success(s.git().args(args)))
}

fn tree(s: &Sandbox, path: &str, data: &str) -> String {
    let blob = string(success_with_input(
        s.git().args(["hash-object", "-w", "--stdin"]),
        data.as_bytes(),
    ));
    string(success_with_input(
        s.git().arg("mktree"),
        format!("100644 blob {blob}\t{path}\n").as_bytes(),
    ))
}

fn commit(s: &Sandbox, tree: &str, parents: &[&str], label: &str) -> String {
    let mut args = vec!["commit-tree", tree, "-m", label];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    git(s, &args)
}

// Independent merges of all the specified bases, with different first parents.
fn cross(s: &Sandbox, parents: &[&str], ours: &str, theirs: &str) {
    let left = commit(s, ours, parents, "left");
    let right = commit(
        s,
        theirs,
        &parents.iter().rev().copied().collect::<Vec<_>>(),
        "right",
    );
    success(s.git().args(["reset", "--hard", &left]));
    success(s.git().args(["update-ref", "refs/heads/topic", &right]));
    let args = ["merge-base", "--all", "HEAD", "topic"];
    let mut expected = parents.to_vec();
    expected.sort();
    let native = git(s, &args);
    let mut actual: Vec<_> = native.lines().collect();
    actual.sort();
    assert_eq!(actual, expected);
    assert_eq!(string(success(s.cogit().args(args))), expected.join("\n"));
}

// Native Git may write the synthesized base blob. Keep that object and all
// transient merge state out of the repository under test.
fn oracle(s: &Sandbox, conflict: bool) -> Vec<u8> {
    let native = Sandbox::new();
    let run = || {
        let mut cmd = native.git_raw();
        cmd.env(
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            s.work.join(".cogit/objects"),
        );
        cmd
    };
    success(run().args(["init", "-qb", "main"]));
    success(run().args(["reset", "--hard", &git(s, &["rev-parse", "HEAD"])]));
    let out = run()
        .args(["merge", "--no-commit", &git(s, &["rev-parse", "topic"])])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(i32::from(conflict)), "{out:?}");
    if conflict {
        success(run().args(["ls-files", "-u", "-z"]))
    } else {
        success(run().arg("write-tree"))
    }
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap().map(Result::unwrap) {
        let path = entry.path();
        if path.is_dir() {
            result.extend(files(&path));
        } else {
            result.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    result
}

fn refuse(s: &Sandbox, args: &[&str], reason: &str) {
    let before = files(&s.work);
    let out = s.cogit().args(args).output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    let error = string(out.stderr);
    assert!(
        error.contains(reason) && !error.contains("panicked"),
        "{error}"
    );
    assert_eq!(files(&s.work), before);
}

fn commits(s: &Sandbox) -> usize {
    git(
        s,
        &[
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objecttype)",
        ],
    )
    .lines()
    .filter(|kind| *kind == "commit")
    .count()
}

fn clean(s: &Sandbox) {
    let count = commits(s);
    let expected = oracle(s, false);
    let parents = git(s, &["rev-parse", "HEAD", "topic"]).replace('\n', " ");
    success(s.cogit().args(MERGE));
    assert_eq!(
        success(s.git().args(["rev-parse", "HEAD^{tree}"])),
        expected
    );
    assert_eq!(git(s, &["log", "-1", "--format=%P"]), parents);
    assert_eq!(commits(s), count + 1);
    assert_eq!(
        git(s, &["for-each-ref", "--format=%(refname)"]),
        "refs/heads/main\nrefs/heads/topic"
    );
    assert!(!s.work.join(STATE).exists());
    assert!(success(s.cogit().arg("status")).is_empty());
    success(s.git().args(["fsck", "--strict"]));
}

fn renamed(s: &Sandbox) -> [String; 2] {
    let root = commit(
        s,
        &tree(s, "old", "one\ntwo\nthree\nfour\nfive\n"),
        &[],
        "root",
    );
    [
        commit(
            s,
            &tree(s, "new", "ONE\ntwo\nthree\nfour\nfive\n"),
            &[&root],
            "rename",
        ),
        commit(
            s,
            &tree(s, "old", "one\ntwo\nthree\nfour\nFIVE\n"),
            &[&root],
            "edit",
        ),
    ]
}

#[test]
fn nested_criss_cross_follows_renames_in_the_base_and_final_merge() {
    let s = init();
    let [a, b] = renamed(&s);
    // Neither real base suffices. The first virtual base is new:BOTH.
    let c = commit(
        &s,
        &tree(&s, "new", "1\ntwo\nthree\nfour\nFIVE\n"),
        &[&a, &b],
        "first",
    );
    let d = commit(
        &s,
        &tree(&s, "new", "ONE\ntwo\nthree\nfour\n5\n"),
        &[&b, &a],
        "last",
    );
    let left = tree(&s, "again", "I\ntwo\nthree\nfour\n5\n");
    let right = tree(&s, "new", "1\ntwo\nthree\nfour\nV\n");
    for (ours, theirs) in [(&left, &right), (&right, &left)] {
        cross(&s, &[&c, &d], ours, theirs);
        refuse(&s, &["merge-base", "main", "topic"], "multiple merge bases");
        refuse(&s, &["merge", "topic"], "multiple merge bases");
        clean(&s);
        assert_eq!(
            fs::read(s.work.join("again")).unwrap(),
            b"I\ntwo\nthree\nfour\nV\n"
        );
        assert!(!s.work.join("new").exists());
    }
}

#[test]
fn three_bases_need_both_ancestors_of_the_virtual_parent_in_any_order() {
    let s = init();
    let file = |x, y, z| tree(&s, "f", &format!("{x}\ngap\n{y}\ngap\n{z}\n"));
    let root = commit(&s, &file("x", "y", "z"), &[], "root");
    let x = commit(&s, &file("X", "y", "z"), &[&root], "x");
    let y = commit(&s, &file("x", "Y", "z"), &[&root], "y");
    let z = commit(&s, &file("x", "y", "Z"), &[&root], "z");
    // Each pair shares one ancestor. Whichever pair folds first, its
    // virtual child shares TWO with the third. Dropping one causes overlap.
    let a = commit(&s, &file("A", "Y", "z"), &[&x, &y], "a");
    let b = commit(&s, &file("x", "B", "Z"), &[&y, &z], "b");
    let c = commit(&s, &file("X", "y", "C"), &[&z, &x], "c");
    cross(
        &s,
        &[&a, &b, &c],
        &file("ours", "B", "C"),
        &file("A", "B", "theirs"),
    );
    clean(&s);
    assert_eq!(
        fs::read(s.work.join("f")).unwrap(),
        b"ours\ngap\nB\ngap\ntheirs\n"
    );
}

#[test]
fn only_final_conflicts_install_stages_with_the_synthesized_base() {
    let s = init();
    let [a, b] = renamed(&s);
    let left = tree(&s, "new", "ONE\ntwo\nours\nfour\nFIVE\n");
    let right = tree(&s, "new", "ONE\ntwo\ntheirs\nfour\nFIVE\n");
    cross(&s, &[&a, &b], &left, &right);
    let stages = oracle(&s, true);
    let index = s.work.join(".cogit/index");
    let original = fs::read(&index).unwrap();
    let ours = git(&s, &["rev-parse", "HEAD"]);
    let theirs = git(&s, &["rev-parse", "topic"]);
    let count = commits(&s);
    let start = || {
        failure(s.cogit().args(MERGE));
        assert!(s.work.join(STATE).is_file());
        assert_eq!(commits(&s), count);
        assert_eq!(success(s.git().args(["ls-files", "-u", "-z"])), stages);
        assert_eq!(success(s.git().args(["show", ":1:new"])), BOTH.as_bytes());
        assert_eq!(git(&s, &["rev-parse", "HEAD"]), ours);
        assert_eq!(
            fs::read(s.work.join("new")).unwrap(),
            success(s.git().args(["show", "HEAD:new"]))
        );
    };
    start();
    // Simulate interruption after recording state but before replacing the index.
    fs::write(&index, &original).unwrap();
    failure(s.cogit().args(["merge", "--continue"]));
    success(s.cogit().args(["merge", "--abort"]));
    assert_eq!(fs::read(index).unwrap(), original);
    assert!(!s.work.join(STATE).exists());
    start();
    success(s.cogit().args(["resolve", "new", "--take", "theirs"]));
    success(s.cogit().args(["merge", "--continue"]));
    assert_eq!(
        git(&s, &["log", "-1", "--format=%P"]),
        format!("{ours} {theirs}")
    );
    assert_eq!(git(&s, &["rev-parse", "HEAD^{tree}"]), right);
    assert!(!s.work.join(STATE).exists());
    let merged = git(&s, &["rev-parse", "HEAD"]);
    success(s.cogit().arg("undo"));
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), ours);
    assert!(success(s.cogit().arg("status")).is_empty());
    success(s.cogit().arg("redo"));
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), merged);
    assert!(success(s.cogit().arg("status")).is_empty());
}

#[test]
fn ambiguous_virtual_names_and_unrelated_histories_do_not_start_sessions() {
    let s = init();
    let original = tree(&s, "old", BOTH);
    let root = commit(&s, &original, &[], "root");
    let a = commit(&s, &tree(&s, "a", BOTH), &[&root], "move left");
    let b = commit(&s, &tree(&s, "b", BOTH), &[&root], "move right");
    cross(&s, &[&a, &b], &original, &original);
    refuse(&s, &MERGE, "conflict in virtual merge base");
    let other = commit(&s, &original, &[], "unrelated");
    cross(&s, &[&a, &other], &original, &original);
    refuse(&s, &MERGE, "unrelated histories");
    success(s.git().args(["reset", "--hard", &a]));
    success(s.git().args(["update-ref", "refs/heads/topic", &other]));
    refuse(&s, &MERGE, "unrelated histories");
}

#[test]
fn missing_recursive_inputs_cannot_be_healed_by_a_synthesized_blob() {
    let s = init();
    let [a, b] = renamed(&s);
    let c = commit(&s, &tree(&s, "new", BOTH), &[&a, &b], "combined");
    let d = commit(&s, &tree(&s, "new", "other"), &[&b, &a], "different");
    cross(
        &s,
        &[&c, &d],
        &tree(&s, "new", "ours"),
        &tree(&s, "new", "theirs"),
    );
    success(s.cogit().args(["commit-graph", "write"]));
    for revision in ["HEAD^^^", "HEAD^^^{tree}", "HEAD^^^:old", "HEAD^:new"] {
        let id = git(&s, &["rev-parse", revision]);
        let path = s.work.join(".cogit/objects").join(&id[..2]).join(&id[2..]);
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        refuse(&s, &MERGE, "object");
        fs::write(path, bytes).unwrap();
    }
}

#[test]
fn repeated_subproblems_are_memoized_and_distinct_work_and_depth_are_bounded() {
    // Every pair at a level needs the entire preceding level. With memoization
    // each level costs width - 1 merges, rather than expanding exponentially.
    for (width, levels, reason) in [(5, 16, "depth limit"), (6, 12, "work limit")] {
        let s = init();
        let t = tree(&s, "file", "constant");
        let mut layer = vec![commit(&s, &t, &[], "root")];
        for i in 1..=levels + 1 {
            let previous: Vec<_> = layer.iter().map(String::as_str).collect();
            layer = (0..width)
                .map(|j| commit(&s, &t, &previous, &j.to_string()))
                .collect();
            if i >= levels {
                cross(
                    &s,
                    &layer.iter().map(String::as_str).collect::<Vec<_>>(),
                    &t,
                    &t,
                );
                if i == levels {
                    success(s.cogit().args(MERGE));
                } else {
                    refuse(&s, &MERGE, reason);
                }
            }
        }
    }
}
