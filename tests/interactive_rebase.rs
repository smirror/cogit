mod common;
use common::{failure, interrupt_before_cursor, success, Sandbox};
use std::fs;
use std::process::Command;

const START: [&str; 5] = ["rebase", "main", "--todo", "todo", "--unpublished"];
const STATE: &str = ".cogit/replay-state";
const CONTINUE: [&str; 2] = ["rebase", "--continue"];
const ABORT: [&str; 2] = ["rebase", "--abort"];

fn git(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args)))
        .unwrap()
        .trim_end()
        .into()
}
fn tip(s: &Sandbox) -> String {
    git(s, &["rev-parse", "HEAD"])
}
fn replay(mut cmd: Command, args: &[&str]) -> Vec<u8> {
    success(
        cmd.args(args)
            .env("GIT_COMMITTER_NAME", "Integrator")
            .env("GIT_COMMITTER_EMAIL", "new@example.org")
            .env("GIT_COMMITTER_DATE", "@1000000000 +0200"),
    )
}
fn contributor(mut cmd: Command, name: &str) -> Command {
    cmd.env("GIT_AUTHOR_NAME", name)
        .env("GIT_AUTHOR_EMAIL", "author@example.org")
        .env("GIT_AUTHOR_DATE", "@900000000 -0430");
    cmd
}

fn series(s: &Sandbox, run: fn(&Sandbox) -> Command) {
    let write = |path: &str, data: &str| fs::write(s.work.join(path), data).unwrap();
    let save = |author: &str, message: &str| {
        success(run(s).args(["add", "-A"]));
        success(contributor(run(s), author).args(["commit", "-m", message]));
    };
    write("remove", "old");
    write("change", "base");
    save("Root", "base");
    success(run(s).args(["branch", "topic"]));
    success(run(s).args(["switch", "topic"]));
    write("a", "first");
    save("Alice", "first");
    write("b", "second");
    save("Bob", "second\n\nKeep this body.");
    fs::remove_file(s.work.join("remove")).unwrap();
    write("change", "modified");
    write("c", "third");
    write("file name", "also third");
    save("Chris", "third");
    write("d", "fourth");
    save("Dana", "fourth");
    success(run(s).args(["switch", "main"]));
    write("upstream", "new base");
    save("Upstream", "upstream");
    success(run(s).args(["switch", "topic"]));
}

fn checkout(s: &Sandbox) -> Vec<Option<Vec<u8>>> {
    [
        "a",
        "b",
        "c",
        "d",
        "change",
        "remove",
        "file name",
        "upstream",
        ".cogit/HEAD",
        ".cogit/index",
        ".cogit/refs/heads/topic",
        ".cogit/refs/heads/main",
        ".cogit/operations",
        ".cogit/worktree-recovery",
    ]
    .map(|p| fs::read(s.work.join(p)).ok())
    .into()
}
fn refuse(s: &Sandbox, args: &[&str]) {
    let state = || (checkout(s), fs::read(s.work.join(STATE)).ok());
    let before = state();
    failure(s.cogit().args(args));
    assert_eq!(state(), before, "{args:?}");
}
fn plan(s: &Sandbox) -> String {
    let before = checkout(s);
    let out = success(s.cogit().args(["rebase", "--plan", "main"]));
    assert_eq!(checkout(s), before);
    assert!(!s.work.join(STATE).exists());
    String::from_utf8(out).unwrap()
}

#[test]
fn reorder_fixup_and_three_way_split_match_native_interactive_rebase() {
    let c = Sandbox::new();
    let g = Sandbox::new();
    success(c.cogit().arg("init"));
    success(g.git_raw().args(["init", "-qb", "main"]));
    series(&c, Sandbox::cogit);
    series(&g, Sandbox::git_raw);
    let log = ["log", "--pretty=raw", "main..HEAD"];
    let originals = success(g.git_raw().args(log));
    assert_eq!(success(c.git().args(log)), originals);
    let old = tip(&c);
    let generated = plan(&c);
    let lines: Vec<_> = generated.lines().collect();
    assert_eq!(lines.len(), 5);
    for (line, rev) in lines[1..].iter().zip(["HEAD~3", "HEAD~2", "HEAD^", "HEAD"]) {
        assert!(line.starts_with(&format!("pick {} # ", git(&c, &["rev-parse", rev]))));
    }
    let todo = format!(
        "{}\n{}\n{}\n{}\n{}\n",
        lines[0],
        lines[2],
        lines[1].replacen("pick", "fixup", 1),
        lines[3].replacen("pick", "edit", 1),
        lines[4]
    );
    for s in [&c, &g] {
        fs::write(s.work.join("todo"), &todo).unwrap();
    }
    // Only the independent Git oracle uses a fixed sequence editor.
    let mut native = g.git_raw();
    native.env("GIT_SEQUENCE_EDITOR", "cp todo");
    replay(native, &["rebase", "-i", "main"]);
    assert!(g.work.join(".git/rebase-merge").is_dir());
    let before = checkout(&c);
    let stop = String::from_utf8(replay(c.cogit(), &START)).unwrap();
    assert!(stop.contains(&git(&c, &["rev-parse", "HEAD^"])));
    assert!(stop.contains("\"remove\"") && stop.contains("\"file name\""));
    assert!(c.work.join(STATE).is_file());
    assert_eq!(checkout(&c), before);
    fs::remove_file(c.work.join("todo")).unwrap();
    success(g.git_raw().args(["reset", "HEAD^"]));
    for (paths, message) in [
        (&["remove", "c"][..], "first part"),
        (&["file name"][..], "second part"),
        (&["change"][..], "last part"),
    ] {
        success(g.git_raw().args(["add", "--"]).args(paths));
        replay(
            contributor(g.git_raw(), "Chris"),
            &["commit", "-m", message],
        );
        let mut args = vec!["rebase", "--continue", "-m", message];
        if message != "last part" {
            args.push("--split");
            args.extend(paths);
            let out = String::from_utf8(replay(c.cogit(), &args)).unwrap();
            assert!(!out.contains("\"remove\""));
            assert_eq!(checkout(&c), before);
        } else {
            replay(g.git_raw(), &CONTINUE);
            assert_eq!(
                replay(c.cogit(), &args),
                success(g.git_raw().args(["rev-parse", "HEAD"]))
            );
        }
    }
    assert!(!g.work.join(".git/rebase-merge").exists());
    assert!(!c.work.join(STATE).exists());
    // Every ID, tree, ordered parent, signature, date and message, not just the tip.
    for check in [
        &log[..],
        &["symbolic-ref", "HEAD"],
        &["ls-files", "--stage"],
    ] {
        assert_eq!(
            success(c.git().args(check)),
            success(g.git_raw().args(check))
        );
    }
    assert_eq!(git(&c, &["rev-list", "--count", "main..HEAD"]), "5");
    assert_eq!(
        git(&c, &["rev-parse", &format!("refs/cogit/backup/{old}")]),
        old
    );
    let new = tip(&c);
    assert!(success(c.cogit().arg("status")).is_empty());
    success(c.cogit().arg("undo"));
    assert_eq!(tip(&c), old);
    assert_eq!(success(c.git().args(log)), originals);
    assert!(!c.work.join("upstream").exists());
    success(c.cogit().arg("redo"));
    assert_eq!(tip(&c), new);
    success(c.git().args(["fsck", "--strict"]));
}

fn local() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("change"), "base").unwrap();
    success(s.cogit().args(["track", "change"]));
    success(s.cogit().args(["save", "base"]));
    success(s.cogit().args(["switch", "topic"]));
    fs::write(s.work.join("a"), "one").unwrap();
    fs::write(s.work.join("change"), "topic").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "first"]));
    fs::write(s.work.join("b"), "two").unwrap();
    success(s.cogit().args(["track", "b"]));
    success(s.cogit().args(["save", "second"]));
    s
}

#[test]
fn malformed_incomplete_stale_or_unconfirmed_plans_cannot_start() {
    let s = local();
    let todo = s.work.join("todo");
    let text = plan(&s);
    let lines: Vec<_> = text.lines().collect();
    let id = git(&s, &["rev-parse", "HEAD^"]);
    for bad in [
        String::new(),
        lines[..2].join("\n"),
        lines[1..].join("\n"),
        text.replace("refs/heads/topic", "refs/heads/main"),
        text.replace(&id, &id[..8]),
        text.replace(&id, &tip(&s)),
        text.replace(&id, &git(&s, &["rev-parse", "main"])),
        text.replace("pick", "fixup"),
        text.replace("pick", "drop"),
        text.replace(" #", " junk #"),
        format!("{text}exec touch forbidden\n"),
        format!("{text}{}\n", lines[1]),
        format!("{text}\0"),
    ] {
        fs::write(&todo, bad).unwrap();
        refuse(&s, &START);
    }
    assert!(!s.work.join("forbidden").exists());
    fs::write(&todo, &text).unwrap();
    for args in [
        &START[..4],
        &["rebase", "main", "--unpublished"],
        &["rebase", "--plan", "HEAD"],
        &[
            "rebase",
            "--plan",
            "--todo",
            "todo",
            "--unpublished",
            "main",
        ],
        &["cherry-pick", "--plan", "main"],
    ] {
        refuse(&s, args);
    }
    fs::write(s.work.join("a"), "dirty").unwrap();
    refuse(&s, &START);
    success(s.cogit().args(["add", "a"]));
    fs::write(s.work.join("a"), "one").unwrap();
    refuse(&s, &START);
    success(s.cogit().args(["unpick", "a"]));
    let head = s.work.join(".cogit/HEAD");
    let orig = fs::read(&head).unwrap();
    fs::write(&head, format!("{}\n", tip(&s))).unwrap();
    refuse(&s, &START);
    fs::write(&head, orig).unwrap();
    fs::rename(&todo, s.work.join("original")).unwrap();
    std::os::unix::fs::symlink("original", &todo).unwrap();
    refuse(&s, &START);
    fs::remove_file(&todo).unwrap();
    fs::write(&todo, &text).unwrap();
    let cursor = s.work.join(".cogit/operations");
    let before = fs::read(&cursor).unwrap();
    // An unchanged plan on its existing base can reproduce the exact old ID.
    let old = tip(&s);
    assert_eq!(replay(s.cogit(), &START), format!("{old}\n").as_bytes());
    assert_eq!(tip(&s), old);
    assert_eq!(fs::read(cursor).unwrap(), before);
    assert!(!s.work.join(STATE).exists());
}

#[test]
fn private_split_refuses_dirty_or_stale_abort_and_invalid_selections() {
    let s = local();
    let old = tip(&s);
    let dir = s.work.join(".cogit");
    let state = s.work.join(STATE);
    fs::write(s.work.join("todo"), plan(&s).replacen("pick", "edit", 1)).unwrap();
    let before = checkout(&s);
    success(s.cogit().args(START));
    for args in [
        &["--take", "ours"][..],
        &["--split", "a"],
        &["-m", "  "],
        &["-m", "x", "--split", "missing"],
        &["-m", "x", "--split", "a", "a"],
        &["-m", "x", "--split", "a", "change"],
        &["-m", "x", "--split", "../a"],
        &["-m", "x", "--split", "b"],
    ] {
        refuse(&s, &[&CONTINUE[..], args].concat());
    }
    let split = ["rebase", "--continue", "--split", "a", "-m", "part"];
    success(s.cogit().args(split));
    for args in [
        &split[..],
        &["undo"],
        &["gc", "--apply"],
        &["add", "a"],
        &["cherry-pick", "--abort"],
        &START,
    ] {
        refuse(&s, args);
    }
    let saved = fs::read(&state).unwrap();
    fs::write(&state, &saved[1..]).unwrap();
    refuse(&s, &ABORT);
    refuse(&s, &CONTINUE);
    fs::write(&state, &saved).unwrap();
    for (name, replacement) in [
        ("a", "later edit"),
        (".cogit/HEAD", "ref: refs/heads/main\n"),
        (
            ".cogit/refs/heads/topic",
            &format!("{}\n", git(&s, &["rev-parse", "main"])),
        ),
    ] {
        let path = s.work.join(name);
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, replacement).unwrap();
        refuse(&s, &ABORT);
        refuse(&s, &CONTINUE);
        fs::write(path, bytes).unwrap();
    }
    for name in [
        "index.lock",
        "HEAD.lock",
        "refs/heads/topic.lock",
        "worktree-recovery",
    ] {
        let lock = dir.join(name);
        fs::write(&lock, "busy").unwrap();
        refuse(&s, &ABORT);
        if matches!(name, "index.lock" | "worktree-recovery") {
            refuse(&s, &CONTINUE);
        }
        assert_eq!(fs::read(&lock).unwrap(), b"busy");
        fs::remove_file(lock).unwrap();
    }
    success(s.cogit().args(ABORT));
    assert!(!state.exists());
    assert_eq!(checkout(&s), before);
    assert_eq!(tip(&s), old);
}

#[test]
fn conflict_to_edit_and_interrupted_publication_preserve_original_and_resolution() {
    let s = local();
    let old = tip(&s);
    success(s.cogit().args(["switch", "main"]));
    fs::write(s.work.join("change"), "main").unwrap();
    fs::write(s.work.join("upstream"), "new").unwrap();
    success(s.cogit().args(["track", "upstream"]));
    success(s.cogit().args(["save", "main"]));
    success(s.cogit().args(["switch", "topic"]));
    let dir = s.work.join(".cogit");
    let cursor = dir.join("operations");
    let before = fs::read(&cursor).unwrap();
    let state = s.work.join(STATE);
    let text = plan(&s)
        .replacen("pick", "edit", 1)
        .replacen("pick", "fixup", 1);
    fs::write(s.work.join("todo"), text).unwrap();
    let original = checkout(&s);
    failure(s.cogit().args(START));
    assert!(state.exists());
    assert_eq!(checkout(&s), original);
    refuse(&s, &["rebase", "--continue", "-m", "premature"]);
    refuse(&s, &CONTINUE);
    fs::write(s.work.join("answer"), "resolved").unwrap();
    let out = success(s.cogit().args(["rebase", "--continue", "--file", "answer"]));
    assert!(out.starts_with(b"Editing "));
    fs::remove_file(s.work.join("answer")).unwrap();
    assert_eq!(checkout(&s), original);
    let lock = dir.join("refs/heads/topic.lock");
    fs::write(&lock, "busy").unwrap();
    failure(s.cogit().args(CONTINUE));
    assert_eq!(fs::read(&lock).unwrap(), b"busy");
    assert_eq!(checkout(&s), original);
    fs::remove_file(lock).unwrap();
    let ready = fs::read(&state).unwrap();
    refuse(&s, &["rebase", "--continue", "--take", "ours"]);
    refuse(&s, &["rebase", "--continue", "-m", "different"]);
    fs::write(s.work.join("upstream"), "private").unwrap();
    refuse(&s, &CONTINUE);
    fs::remove_file(s.work.join("upstream")).unwrap();
    success(s.cogit().args(CONTINUE));
    let after = fs::read(&cursor).unwrap();
    let new = tip(&s);
    assert_eq!(
        git(&s, &["rev-parse", "HEAD^"]),
        git(&s, &["rev-parse", "main"])
    );
    assert_eq!(git(&s, &["show", "-s", "--format=%s"]), "first");
    assert_eq!(fs::read(s.work.join("change")).unwrap(), b"resolved");
    assert_eq!(fs::read(s.work.join("b")).unwrap(), b"two");
    // Reconstitute both sides of the branch publication boundary. The
    // sequencer must not bypass the checkout journal, even for abort.
    for published in [false, true] {
        fs::write(&state, &ready).unwrap();
        interrupt_before_cursor(&s, &before, &after);
        if !published {
            fs::write(dir.join("refs/heads/topic"), format!("{old}\n")).unwrap();
        }
        refuse(&s, &ABORT);
        refuse(&s, &CONTINUE);
        if !published {
            // Recovery cannot infer who installed even the expected bytes.
            failure(s.cogit().arg("recover"));
            assert_eq!(fs::read(s.work.join("change")).unwrap(), b"resolved");
            for name in ["change", "upstream"] {
                fs::rename(s.work.join(name), s.work.join(format!("saved-{name}"))).unwrap();
            }
        }
        success(s.cogit().arg("recover"));
        if published {
            assert_eq!(fs::read(&cursor).unwrap(), after);
            refuse(&s, &ABORT);
        } else {
            assert_eq!(checkout(&s), original);
        }
        success(s.cogit().args(CONTINUE));
        assert!(!state.exists());
        assert_eq!(tip(&s), new);
        assert_eq!(fs::read(&cursor).unwrap(), after);
    }
    success(s.cogit().arg("undo"));
    assert_eq!(tip(&s), old);
    assert_eq!(fs::read(s.work.join("change")).unwrap(), b"topic");
    assert!(!s.work.join("upstream").exists());
}

#[test]
fn interrupted_first_pick_retries_the_validated_order_on_the_existing_base() {
    let s = local();
    let old = tip(&s);
    let before = checkout(&s);
    let generated = plan(&s);
    let lines: Vec<_> = generated.lines().collect();
    let todo = s.work.join("todo");
    fs::write(&todo, format!("{}\n{}\n{}\n", lines[0], lines[2], lines[1])).unwrap();
    // Fail after the private plan has been persisted but before the first
    // rewritten commit is created. Retrying never rereads a replacement file.
    failure(s.cogit().args(START).env("GIT_COMMITTER_DATE", "invalid"));
    assert_eq!(checkout(&s), before);
    assert!(s.work.join(STATE).exists());
    fs::write(todo, generated).unwrap();
    refuse(&s, &["rebase", "--continue", "--take", "theirs"]);
    replay(s.cogit(), &CONTINUE);
    assert_eq!(
        git(&s, &["log", "--format=%s", "main..HEAD"]),
        "first\nsecond"
    );
    assert_eq!(
        git(&s, &["rev-parse", "HEAD^{tree}"]),
        git(&s, &["rev-parse", &format!("{old}^{{tree}}")])
    );
    assert_eq!(
        git(&s, &["rev-parse", "HEAD^^"]),
        git(&s, &["rev-parse", "main"])
    );
    success(s.cogit().arg("undo"));
    assert_eq!(tip(&s), old);
}

#[test]
fn planning_rejects_a_local_merge_and_an_alias_even_with_a_clean_checkout() {
    let s = local();
    let dir = s.work.join(".cogit");
    let request = ["rebase", "--plan", "main"];
    fs::write(dir.join("refs/heads/alias"), "ref: refs/heads/topic\n").unwrap();
    fs::write(dir.join("HEAD"), "ref: refs/heads/alias\n").unwrap();
    refuse(&s, &request);
    fs::write(dir.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
    let tree = git(&s, &["rev-parse", "HEAD^{tree}"]);
    let unrelated = git(&s, &["commit-tree", &tree, "-m", "other"]);
    refuse(&s, &["rebase", "--plan", &unrelated]);
    let merge = git(
        &s,
        &[
            "commit-tree",
            &tree,
            "-p",
            "HEAD",
            "-p",
            &unrelated,
            "-m",
            "merge",
        ],
    );
    fs::write(dir.join("refs/heads/topic"), format!("{merge}\n")).unwrap();
    refuse(&s, &request);
    assert!(!s.work.join(STATE).exists());
}
