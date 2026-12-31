mod common;
use common::{failure, success, success_with_input, Sandbox};
use std::collections::BTreeMap;
use std::fs;

const STATE: &str = ".cogit/merge-state";
const LINES: [&str; 3] = ["merge", "--lines", "topic"];

fn git(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args)))
        .unwrap()
        .trim_end()
        .to_owned()
}

fn worktree(s: &Sandbox) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(&s.work)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name() != ".cogit")
        .map(|entry| {
            (
                entry.file_name().into_string().unwrap(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

// The fixtures are flat. Each list describes a complete tree, including absences.
type Files<'a> = &'a [(&'a str, &'a [u8])];
fn commit(s: &Sandbox, message: &str, files: Files<'_>) {
    for path in worktree(s).keys() {
        fs::remove_file(s.work.join(path)).unwrap();
    }
    for (path, data) in files {
        fs::write(s.work.join(path), data).unwrap();
    }
    success(s.cogit().args(["add", "-A"]));
    success(s.cogit().args(["commit", "-m", message]));
}

fn diverge(base: Files<'_>, ours: Files<'_>, theirs: Files<'_>) -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    commit(&s, "base", base);
    success(s.cogit().args(["switch", "topic"]));
    commit(&s, "theirs", theirs);
    success(s.cogit().args(["switch", "main"]));
    commit(&s, "ours", ours);
    s
}

fn published(s: &Sandbox) -> BTreeMap<String, Vec<u8>> {
    let mut state = worktree(s);
    for path in [
        ".cogit/HEAD",
        ".cogit/refs/heads/main",
        ".cogit/refs/heads/topic",
        ".cogit/operations",
    ] {
        state.insert(path.into(), fs::read(s.work.join(path)).unwrap());
    }
    assert!(!s.work.join(".cogit/worktree-recovery").exists());
    state
}

fn refuse(s: &Sandbox, args: &[&str]) {
    let before = published(s);
    let pending = || [".cogit/index", STATE].map(|path| fs::read(s.work.join(path)).ok());
    let old = pending();
    failure(s.cogit().args(args));
    assert_eq!(published(s), before, "{args:?}");
    assert_eq!(pending(), old, "{args:?}");
}

#[test]
fn merge_base_matches_git_and_prunes_dominated_crisscross_ancestors() {
    let s = diverge(&[("a", b"root")], &[("a", b"one")], &[("a", b"two")]);
    let root = git(&s, &["merge-base", "main", "topic"]);
    let left = git(&s, &["rev-parse", "main"]);
    let right = git(&s, &["rev-parse", "topic"]);
    for pair in [["HEAD", "topic"], ["topic", &root], [&left, "main"]] {
        for all in [false, true] {
            let mut args = vec!["merge-base"];
            if all {
                args.push("--all");
            }
            args.extend(pair);
            assert_eq!(success(s.cogit().args(&args)), success(s.git().args(&args)));
        }
    }

    // Two independent merges of the same tips, not one merge and its descendant.
    let tree = git(&s, &["rev-parse", "HEAD^{tree}"]);
    let merge =
        |a: &str, b: &str| git(&s, &["commit-tree", &tree, "-p", a, "-p", b, "-m", "cross"]);
    let a = merge(&left, &right);
    let b = merge(&right, &left);
    success(s.git().args(["update-ref", "refs/heads/main", &a, &left]));
    success(s.git().args(["update-ref", "refs/heads/topic", &b, &right]));
    let args = ["merge-base", "--all", "main", "topic"];
    let sorted = |bytes| {
        let mut ids: Vec<_> = String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        ids.sort();
        ids
    };
    let expected = sorted(success(s.git().args(args)));
    assert_eq!(expected.len(), 2);
    assert_eq!(sorted(success(s.cogit().args(args))), expected);
    // Unlike Git's unspecified single choice, cogit requires a unique base here.
    refuse(&s, &["merge-base", "main", "topic"]);
    refuse(&s, &["merge", "topic"]);
    refuse(&s, &LINES);

    let other = git(&s, &["commit-tree", &tree, "-m", "unrelated"]);
    let result = s
        .cogit()
        .args(["merge-base", "HEAD", &other])
        .output()
        .unwrap();
    assert!(!result.status.success() && result.stdout.is_empty());
}

fn assert_merge(s: &Sandbox, ours: &str, theirs: &str, files: Files<'_>) {
    assert!(!s.work.join(STATE).exists());
    assert_eq!(git(s, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert_eq!(git(s, &["rev-parse", "topic"]), theirs);
    assert_eq!(
        git(s, &["log", "-1", "--format=%P"]),
        format!("{ours} {theirs}")
    );
    // Build the oracle from literal bytes, not from the resulting index or checkout.
    let mut records = String::new();
    for (path, data) in files {
        let hash = success_with_input(s.git().args(["hash-object", "--stdin"]), data);
        records.push_str(&format!(
            "100644 blob {}\t{path}\n",
            String::from_utf8(hash).unwrap().trim()
        ));
    }
    let tree = success_with_input(s.git().arg("mktree"), records.as_bytes());
    assert_eq!(success(s.git().args(["rev-parse", "HEAD^{tree}"])), tree);
    assert_eq!(
        worktree(s),
        files
            .iter()
            .map(|(p, b)| (p.to_string(), b.to_vec()))
            .collect()
    );
    success(s.git().args(["diff", "--cached", "--exit-code", "HEAD"]));
    success(s.git().args(["fsck", "--strict"]));
    assert!(success(s.cogit().arg("status")).is_empty());
}

fn disjoint() -> Sandbox {
    diverge(
        &[("note", b"one\ntwo\nthree\nfour\nfive"), ("old", b"remove")],
        &[
            ("note", b"intro\none\ntwo\nthree\nfour\nfive"),
            ("old", b"remove"),
        ],
        &[("note", b"one\ntwo\nthree\nend"), ("new", b"\0\xff")],
    )
}

#[test]
fn only_lines_combines_separated_insert_and_replace_without_final_newline() {
    let s = disjoint();
    let ours = git(&s, &["rev-parse", "HEAD"]);
    let theirs = git(&s, &["rev-parse", "topic"]);
    refuse(&s, &["merge", "topic"]);
    success(s.cogit().args(LINES));
    assert_merge(
        &s,
        &ours,
        &theirs,
        &[("note", b"intro\none\ntwo\nthree\nend"), ("new", b"\0\xff")],
    );
    let before = published(&s);
    assert_eq!(success(s.cogit().args(LINES)), b"Already up to date\n");
    assert_eq!(published(&s), before);
}

fn conflicts() -> Sandbox {
    diverge(
        &[
            ("text", b"a\nb\n"),
            ("binary", b"a\n\0\nz\n"),
            ("gone-here", b"base"),
            ("gone-there", b"base"),
            ("clean", b"before"),
        ],
        &[
            ("text", b"a\nours\nb\n"),
            ("binary", b"O\n\0\nz\n"),
            ("added", b"here"),
            ("same", b"both"),
            ("gone-there", b"modified"),
            ("clean", b"before"),
        ],
        &[
            ("text", b"a\ntheirs\nb\n"),
            ("binary", b"a\n\0\nT\n"),
            ("added", b"there"),
            ("same", b"both"),
            ("gone-here", b"restored"),
            ("clean", b"after"),
            ("incoming", b"new"),
        ],
    )
}

fn start_conflict(s: &Sandbox) {
    let before = published(s);
    failure(s.cogit().args(LINES));
    assert!(s.work.join(STATE).is_file());
    assert_eq!(published(s), before);
    assert!(!success(s.git().args(["ls-files", "-u"])).is_empty());
}

#[test]
fn git_stages_match_then_resolutions_publish_as_one_undoable_merge() {
    let s = conflicts();
    let ours = git(&s, &["rev-parse", "HEAD"]);
    let theirs = git(&s, &["rev-parse", "topic"]);
    let base = git(&s, &["merge-base", &ours, &theirs]);
    let before = worktree(&s);
    let index = git(&s, &["ls-files", "--stage"]);
    let native = |args: &[&str]| {
        success(
            s.git()
                .env("GIT_INDEX_FILE", s.work.join(".cogit/oracle-index"))
                .args(args),
        )
    };
    native(&["read-tree", "-i", "-m", &base, &ours, &theirs]);
    let stages = ["ls-files", "-u", "-z"];
    let expected = native(&stages);
    assert_eq!(expected.iter().filter(|&&b| b == 0).count(), 12);
    start_conflict(&s);
    assert_eq!(success(s.git().args(stages)), expected);
    let all = ["ls-files", "--stage", "-z"];
    assert_eq!(success(s.cogit().args(all)), native(&all));
    refuse(&s, &["merge", "--continue"]);
    refuse(&s, &["resolve", "clean", "--take", "ours"]);
    refuse(&s, &["resolve", "text", "--file", "missing"]);
    refuse(
        &s,
        &["resolve", "text", "--take", "ours", "--file", "clean"],
    );
    for (path, choice) in [
        ("added", "ours"),
        ("binary", "theirs"),
        ("gone-there", "delete"),
        ("gone-here", "theirs"),
    ] {
        success(s.cogit().args(["resolve", path, "--take", choice]));
        assert_eq!(worktree(&s), before);
        assert!(success(s.git().args(["ls-files", "-u", "--", path])).is_empty());
    }
    refuse(&s, &["merge", "--continue"]);
    fs::write(s.work.join("answer"), b"reviewed\n").unwrap();
    success(s.cogit().args(["resolve", "text", "--file", "answer"]));
    assert_eq!(fs::read(s.work.join("answer")).unwrap(), b"reviewed\n");
    fs::remove_file(s.work.join("answer")).unwrap();
    assert_eq!(worktree(&s), before);
    assert!(success(s.git().args(stages)).is_empty());
    assert_eq!(success(s.git().args(["show", ":text"])), b"reviewed\n");
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), ours);
    success(s.cogit().args(["merge", "--continue"]));
    let final_files: Files<'_> = &[
        ("text", b"reviewed\n"),
        ("binary", b"a\n\0\nT\n"),
        ("added", b"here"),
        ("same", b"both"),
        ("gone-here", b"restored"),
        ("clean", b"after"),
        ("incoming", b"new"),
    ];
    assert_merge(&s, &ours, &theirs, final_files);
    let merged = git(&s, &["rev-parse", "HEAD"]);
    success(s.cogit().arg("undo"));
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), ours);
    assert_eq!(git(&s, &["ls-files", "--stage"]), index);
    assert_eq!(worktree(&s), before);
    assert!(!s.work.join(STATE).exists());
    success(s.cogit().arg("redo"));
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), merged);
    assert_merge(&s, &ours, &theirs, final_files);
}

#[test]
fn abort_handles_partial_resolution_and_interruption_with_original_index() {
    let s = conflicts();
    let before = published(&s);
    let index = s.work.join(".cogit/index");
    let original = fs::read(&index).unwrap();
    let entries = git(&s, &["ls-files", "--stage"]);
    for interrupted in [false, true] {
        start_conflict(&s);
        if interrupted {
            // Crash after recording the merge but before installing the conflict index.
            fs::write(&index, &original).unwrap();
            refuse(&s, &["merge", "--continue"]);
        } else {
            success(s.cogit().args(["resolve", "added", "--take", "theirs"]));
        }
        refuse(&s, &["undo"]);
        refuse(&s, &["switch", "topic"]);
        success(s.cogit().args(["merge", "--abort"]));
        assert!(!s.work.join(STATE).exists());
        assert_eq!(git(&s, &["ls-files", "--stage"]), entries);
        assert_eq!(published(&s), before);
        assert!(success(s.cogit().arg("status")).is_empty());
    }
    refuse(&s, &["merge", "--continue"]);
    refuse(&s, &["merge", "--abort"]);
}

#[test]
fn unrelated_index_replacement_is_not_treated_as_a_resolution_or_interruption() {
    let s = conflicts();
    start_conflict(&s);
    let index = s.work.join(".cogit/index");
    let pending = fs::read(&index).unwrap();
    success(s.git().args(["read-tree", "--reset", "topic"]));
    refuse(&s, &["resolve", "text", "--take", "ours"]);
    refuse(&s, &["merge", "--continue"]);
    refuse(&s, &["merge", "--abort"]);
    fs::write(index, pending).unwrap();
    success(s.cogit().args(["merge", "--abort"]));
    assert!(success(s.cogit().arg("status")).is_empty());
}

#[test]
fn dirty_staged_untracked_and_locked_clean_merges_are_not_published() {
    let s = disjoint();
    for name in [
        "new",
        ".cogit/index.lock",
        ".cogit/HEAD.lock",
        ".cogit/refs/heads/main.lock",
        ".cogit/refs/heads/topic.lock",
    ] {
        let path = s.work.join(name);
        fs::write(&path, b"keep").unwrap();
        refuse(&s, &LINES);
        assert_eq!(fs::read(&path).unwrap(), b"keep");
        fs::remove_file(path).unwrap();
    }
    fs::write(s.work.join("note"), b"local draft").unwrap();
    refuse(&s, &LINES);
    success(s.cogit().args(["add", "note"]));
    refuse(&s, &LINES);
}

#[test]
fn continuation_rechecks_both_tips_locks_and_late_worktree_edits() {
    let s = diverge(&[("f", b"base")], &[("f", b"ours")], &[("f", b"theirs")]);
    start_conflict(&s);
    success(s.cogit().args(["resolve", "f", "--take", "theirs"]));
    let check = || {
        let before = published(&s);
        failure(s.cogit().args(["merge", "--continue"]));
        assert_eq!(published(&s), before);
        assert!(s.work.join(STATE).exists());
    };
    for name in ["main", "topic"] {
        let reference = format!("refs/heads/{name}");
        let id = git(&s, &["rev-parse", name]);
        let parent = git(&s, &["rev-parse", &format!("{name}^")]);
        success(s.git().args(["update-ref", &reference, &parent, &id]));
        check();
        success(s.git().args(["update-ref", &reference, &id, &parent]));
    }
    let lock = s.work.join(".cogit/refs/heads/main.lock");
    fs::write(&lock, b"busy").unwrap();
    check();
    assert_eq!(fs::read(&lock).unwrap(), b"busy");
    fs::remove_file(lock).unwrap();
    fs::write(s.work.join("f"), b"late edit").unwrap();
    check();
    success(s.cogit().args(["merge", "--abort"]));
    assert_eq!(fs::read(s.work.join("f")).unwrap(), b"late edit");
    assert_eq!(git(&s, &["show", ":f"]), "ours");
}

#[test]
fn repeated_lines_cannot_supply_a_false_separator() {
    // Either removing or inserting an `a` could touch the changed first line.
    for ours in [b"a\na\n".as_slice(), b"a\na\na\na\n"] {
        let s = diverge(
            &[("note", b"a\na\na\n")],
            &[("note", ours)],
            &[("note", b"X\na\na\n")],
        );
        start_conflict(&s);
        assert_eq!(git(&s, &["ls-files", "-u"]).lines().count(), 3);
    }
}

#[test]
fn repeated_lines_away_from_the_other_edit_still_merge() {
    let s = diverge(
        &[("note", b"a\na\na\nsep\nend\n")],
        &[("note", b"a\na\nsep\nend\n")],
        &[("note", b"a\na\na\nsep\nEND\n")],
    );
    success(s.cogit().args(LINES));
    assert_eq!(fs::read(s.work.join("note")).unwrap(), b"a\na\nsep\nEND\n");
}

#[test]
fn large_insertions_share_one_anchor_budget() {
    // Each insertion needs about 2.25 million cells, below the limit alone.
    let base = "a\n".repeat(1500);
    let ours = format!("{base}{}", "x\n".repeat(1500));
    let theirs = format!("{}{base}", "y\n".repeat(1500));
    let s = diverge(
        &[("note", base.as_bytes())],
        &[("note", ours.as_bytes())],
        &[("note", theirs.as_bytes())],
    );
    start_conflict(&s);
}
