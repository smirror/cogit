mod common;

use common::{failure, success, success_with_input, Sandbox};
use std::fs;

fn graph(s: &Sandbox, native: bool) -> Vec<String> {
    success(s.cogit().arg("init"));
    let cmd = || if native { s.git() } else { s.cogit() };
    let tree = success_with_input(cmd().arg("mktree"), b"");
    let tree = std::str::from_utf8(&tree).unwrap().trim();
    let create = |msg: &str, parents: &[&str]| {
        let mut c = cmd();
        c.args(["commit-tree", tree, "-m", msg]);
        for id in parents {
            c.args(["-p", id]);
        }
        String::from_utf8(success(&mut c))
            .unwrap()
            .trim()
            .to_owned()
    };
    let root = create("root", &[]);
    let left = create("left", &[&root]);
    let right = create("right", &[&root]);
    let tip = create("merge\n\nbody", &[&left, &right]);
    success(cmd().args(["update-ref", "HEAD", &tip, &"0".repeat(40)]));
    vec![tip, left, right, root]
}

#[test]
fn git_and_cogit_follow_both_parents_and_visit_the_shared_root_once() {
    let mut previous = None;
    for native in [true, false] {
        let s = Sandbox::new();
        let ids = graph(&s, native);
        let log = success(s.cogit().arg("log"));
        assert_eq!(log, success(s.cogit().args(["history", "main"])));
        let text = std::str::from_utf8(&log).unwrap();
        assert!(text.contains("    merge\n    \n    body\n"));
        let visited: Vec<_> = text
            .lines()
            .filter_map(|l| l.strip_prefix("commit "))
            .collect();
        assert_eq!(visited, ids);
        let actual = success(s.cogit().args(["log", "--oneline", "refs/heads/main"]));
        let expected = format!(
            "{} merge\n{} left\n{} right\n{} root\n",
            ids[0], ids[1], ids[2], ids[3]
        );
        assert_eq!(actual, expected.as_bytes());
        let git = success(s.git().args(["log", "--format=%H %s", "HEAD"]));
        let mut git_lines: Vec<_> = std::str::from_utf8(&git).unwrap().lines().collect();
        let mut lines: Vec<_> = expected.lines().collect();
        git_lines.sort();
        lines.sort();
        assert_eq!(lines, git_lines);
        assert_eq!(
            success(s.cogit().args(["log", "--oneline", &ids[3]])),
            format!("{} root\n", ids[3]).as_bytes()
        );
        if let Some(other) = previous {
            assert_eq!(ids, other);
        }
        previous = Some(ids);
    }
}

#[test]
fn a_missing_parent_is_not_a_shorter_successful_history() {
    let s = Sandbox::new();
    let ids = graph(&s, true);
    let root = &ids[3];
    let path = s
        .work
        .join(".cogit/objects")
        .join(&root[..2])
        .join(&root[2..]);
    fs::remove_file(path).unwrap();
    for cmd in ["log", "history"] {
        failure(s.cogit().arg(cmd));
        failure(s.cogit().args([cmd, "--oneline"]));
    }
    let tree = success_with_input(s.git().arg("mktree"), b"");
    failure(
        s.cogit()
            .args(["log", std::str::from_utf8(&tree).unwrap().trim()]),
    );
}

#[test]
fn packed_data_is_reported_as_unsupported_not_unborn_or_missing() {
    for (args, description) in [
        (["pack-refs", "--all"], "packed-refs"),
        (["repack", "-ad"], "pack"),
    ] {
        let s = Sandbox::new();
        let ids = graph(&s, true);
        success(s.git().args(args));
        assert_eq!(
            success(s.git().args(["rev-parse", "HEAD"])),
            format!("{}\n", ids[0]).as_bytes()
        );
        let result = s.cogit().arg("log").output().unwrap();
        assert!(
            !result.status.success() && result.stdout.is_empty(),
            "{result:?}"
        );
        let message = String::from_utf8(result.stderr).unwrap();
        assert!(
            message.contains(description) && message.contains("unsupported"),
            "{message}"
        );
        failure(
            s.cogit()
                .args(["update-ref", "HEAD", &ids[1], &"0".repeat(40)]),
        );
        assert_eq!(
            success(s.git().args(["rev-parse", "HEAD"])),
            format!("{}\n", ids[0]).as_bytes()
        );
    }
}
