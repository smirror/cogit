mod common;

use common::{failure, success, Sandbox};
use std::fs;
use std::process::Command;

fn git(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args)))
        .unwrap()
        .trim_end()
        .into()
}

fn head(s: &Sandbox) -> String {
    git(s, &["rev-parse", "HEAD"])
}

// Build the two histories independently. The original author, original
// committer and person doing the replay must all be distinguishable.
fn series(s: &Sandbox, run: fn(&Sandbox) -> Command) {
    let save = |path: &str, text: &str, message: &str| {
        fs::write(s.work.join(path), text).unwrap();
        success(run(s).args(["add", path]));
        success(
            run(s)
                .args(["commit", "-m", message])
                .env("GIT_AUTHOR_NAME", "Contributor")
                .env("GIT_AUTHOR_EMAIL", "author@example.org")
                .env("GIT_AUTHOR_DATE", "@900000000 -0430"),
        );
    };
    save("note", "one\ntwo\nthree\n", "root");
    success(run(s).args(["branch", "topic"]));
    success(run(s).args(["switch", "topic"]));
    save("extra", "first patch\n", "add file");
    save(
        "note",
        "topic\ntwo\nthree\n",
        "edit first line\n\nKeep this body.",
    );
    success(run(s).args(["switch", "main"]));
    save("note", "one\ntwo\nmain\n", "edit last line");
}

fn replay(mut cmd: Command, args: &[&str]) -> Vec<u8> {
    success(
        cmd.args(args)
            .env("GIT_COMMITTER_NAME", "Integrator")
            .env("GIT_COMMITTER_EMAIL", "new@example.org")
            .env("GIT_COMMITTER_DATE", "@1000000000 +0200"),
    )
}

#[test]
fn already_applied_patch_reports_empty_commit_and_keeps_machine_output() {
    for command in ["cherry-pick", "rebase"] {
        let s = Sandbox::new();
        success(s.cogit().arg("init"));
        let save = |text: &str, message: &str| {
            fs::write(s.work.join("note"), text).unwrap();
            success(s.cogit().args(["track", "note"]));
            success(s.cogit().args(["save", message]));
            head(&s)
        };
        save("a", "root");
        success(s.cogit().args(["branch", "topic"]));
        let main = save("b", "upstream");
        success(s.cogit().args(["switch", "topic"]));
        let patch = save("b", "local");
        if command == "cherry-pick" {
            success(s.cogit().args(["switch", "main"]));
        }
        let target = if command == "cherry-pick" {
            "topic"
        } else {
            "main"
        };
        let out = s.cogit().args([command, target]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("empty commit") && err.contains(&patch),
            "{command}: {err}"
        );
        assert_eq!(out.stdout, format!("{}\n", head(&s)).as_bytes());
        assert_eq!(git(&s, &["rev-parse", "HEAD^"]), main);
        assert_eq!(git(&s, &["show", "-s", "--format=%s"]), "local");
        assert!(success(s.git().args(["diff", "HEAD^", "HEAD"])).is_empty());
    }
}

#[test]
fn clean_replays_match_native_git_and_undo_as_one_operation() {
    for args in [["cherry-pick", "topic"], ["rebase", "main"]] {
        let c = Sandbox::new();
        let g = Sandbox::new();
        success(c.cogit().arg("init"));
        success(g.git_raw().args(["init", "-qb", "main"]));
        series(&c, Sandbox::cogit);
        series(&g, Sandbox::git_raw);
        let rebasing = args[0] == "rebase";
        if rebasing {
            success(c.cogit().args(["switch", "topic"]));
            success(g.git_raw().args(["switch", "topic"]));
        }
        let old = head(&c);
        let main = git(&c, &["rev-parse", "main"]);
        let topic = git(&c, &["rev-parse", "topic"]);
        let originals = ["main", "topic^", "topic"].map(|spec| {
            let id = git(&c, &["rev-parse", spec]);
            let raw = success(g.git_raw().args(["cat-file", "commit", spec]));
            assert_eq!(success(c.git().args(["cat-file", "commit", &id])), raw);
            (id, raw)
        });

        replay(g.git_raw(), &args);
        let out = replay(c.cogit(), &args);
        assert_eq!(out, success(g.git_raw().args(["rev-parse", "HEAD"])));
        assert_ne!(head(&c), old);
        assert_ne!(head(&c), topic);
        assert_eq!(
            git(&c, &["rev-parse", args[1]]),
            if rebasing { main.clone() } else { topic }
        );
        assert_eq!(
            git(&c, &["rev-parse", &format!("refs/cogit/backup/{old}")]),
            old
        );
        for (id, raw) in originals {
            assert_eq!(success(c.git().args(["cat-file", "commit", &id])), raw);
        }
        // Include every intermediate ID, parent, tree, raw signatures and message.
        let range = format!("{main}..HEAD");
        for check in [
            &["log", "--pretty=raw", &range][..],
            &["symbolic-ref", "HEAD"],
            &["ls-files", "--stage"],
        ] {
            assert_eq!(
                success(c.git().args(check)),
                success(g.git_raw().args(check))
            );
        }
        assert_eq!(
            git(&c, &["rev-list", "--count", &range]),
            if rebasing { "2" } else { "1" }
        );
        assert_eq!(
            fs::read(c.work.join("note")).unwrap(),
            b"topic\ntwo\nmain\n"
        );
        assert_eq!(c.work.join("extra").exists(), rebasing);
        assert!(success(c.cogit().arg("status")).is_empty());
        success(c.git().args(["fsck", "--strict"]));

        success(c.cogit().arg("undo"));
        assert_eq!(head(&c), old);
        assert!(success(c.cogit().arg("status")).is_empty());
        assert_eq!(
            fs::read(c.work.join("note")).unwrap(),
            success(c.git().args(["show", "HEAD:note"]))
        );
        success(c.cogit().arg("redo"));
        assert_eq!(format!("{}\n", head(&c)).as_bytes(), out);
    }
}

fn save(s: &Sandbox, name: &str, text: &str) {
    fs::write(s.work.join(name), text).unwrap();
    success(s.cogit().args(["add", "-A"]));
    success(s.cogit().args(["commit", "-m", text.trim_end()]));
}

fn diverged() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    save(&s, "note", "base\n");
    success(s.cogit().args(["switch", "topic"]));
    fs::write(s.work.join("extra"), "added\n").unwrap();
    save(&s, "note", "topic\n");
    success(s.cogit().args(["switch", "main"]));
    save(&s, "note", "main\n");
    s
}

fn checkout(s: &Sandbox) -> [Option<Vec<u8>>; 8] {
    [
        "note",
        "extra",
        ".cogit/index",
        ".cogit/HEAD",
        ".cogit/refs/heads/main",
        ".cogit/refs/heads/topic",
        ".cogit/operations",
        ".cogit/worktree-recovery",
    ]
    .map(|path| fs::read(s.work.join(path)).ok())
}

fn reject(s: &Sandbox, args: &[&str], reason: &str) {
    let before = checkout(s);
    let out = s.cogit().args(args).output().unwrap();
    assert!(
        !out.status.success() && out.stdout.is_empty(),
        "{args:?}: {out:?}"
    );
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(
        error.contains(reason) && !error.contains("panicked"),
        "{args:?}: {error}"
    );
    assert_eq!(checkout(s), before);
}

#[test]
fn conflict_blocks_other_writers_and_abort_preserves_local_edits() {
    let s = diverged();
    let state = s.work.join(".cogit/replay-state");
    reject(&s, &["cherry-pick", "topic"], "note");
    let plan = fs::read(&state).unwrap();
    let before = checkout(&s);
    for args in [
        &["switch", "topic"][..],
        &["undo"],
        &["add", "note"],
        &["rebase", "topic"],
        &["rebase", "--abort"],
        &["cherry-pick", "--continue"],
    ] {
        failure(s.cogit().args(args));
        assert_eq!(checkout(&s), before);
        assert_eq!(fs::read(&state).unwrap(), plan);
    }
    fs::write(s.work.join("note"), "later edit\n").unwrap();
    reject(
        &s,
        &["cherry-pick", "--continue", "--take", "theirs"],
        "modified",
    );
    let edited = checkout(&s);
    success(s.cogit().args(["cherry-pick", "--abort"]));
    assert!(!state.exists());
    assert_eq!(checkout(&s), edited);
    assert!(!s.work.join("extra").exists());
}

#[test]
fn publication_retry_uses_the_saved_resolution_and_is_idempotent() {
    let s = diverged();
    let old = head(&s);
    let state = s.work.join(".cogit/replay-state");
    let lock = s.work.join(".cogit/refs/heads/main.lock");
    let file = s.work.join("resolution");
    reject(&s, &["cherry-pick", "topic"], "conflict");
    fs::write(&file, "chosen\n").unwrap();
    fs::write(&lock, "other writer").unwrap();
    let before = checkout(&s);
    failure(
        s.cogit()
            .args(["cherry-pick", "--continue", "--file", "resolution"]),
    );
    assert_eq!(checkout(&s), before);
    assert_eq!(fs::read(&lock).unwrap(), b"other writer");
    let ready = fs::read(&state).unwrap();
    fs::remove_file(lock).unwrap();
    fs::remove_file(file).unwrap();
    for args in [["--take", "theirs"], ["--file", "different"]] {
        reject(
            &s,
            &["cherry-pick", "--continue", args[0], args[1]],
            "already saved",
        );
        assert_eq!(fs::read(&state).unwrap(), ready);
        assert_eq!(checkout(&s), before);
    }
    success(s.cogit().args(["cherry-pick", "--continue"]));
    assert!(!state.exists());
    assert_eq!(git(&s, &["rev-parse", "HEAD^"]), old);
    assert_eq!(fs::read(s.work.join("note")).unwrap(), b"chosen\n");
    assert_eq!(fs::read(s.work.join("extra")).unwrap(), b"added\n");
    // Simulate interruption after checkout but before removing the ready record.
    let after = checkout(&s);
    fs::write(&state, ready).unwrap();
    success(s.cogit().args(["cherry-pick", "--continue"]));
    assert!(!state.exists());
    assert_eq!(checkout(&s), after);
    success(s.cogit().arg("undo"));
    assert_eq!(head(&s), old);
    assert!(!s.work.join("extra").exists());
    assert_eq!(fs::read(s.work.join("note")).unwrap(), b"main\n");
}

#[test]
fn a_rebase_choice_applies_only_to_the_stopped_patch() {
    let s = diverged();
    success(s.cogit().args(["switch", "topic"]));
    save(&s, "note", "second\n");
    let main = git(&s, &["rev-parse", "main"]);
    reject(&s, &["rebase", "main"], "note");
    reject(&s, &["rebase", "--continue", "--take", "ours"], "note");
    success(s.cogit().args(["rebase", "--continue", "--take", "theirs"]));
    assert_eq!(git(&s, &["rev-parse", "HEAD^^"]), main);
    assert_eq!(git(&s, &["show", "HEAD^:note"]), "main");
    assert_eq!(git(&s, &["show", "HEAD^:extra"]), "added");
    assert_eq!(git(&s, &["show", "HEAD:note"]), "second");
    assert!(!s.work.join(".cogit/replay-state").exists());
}

#[test]
fn damaged_rebase_plan_is_preserved_even_on_abort() {
    let s = diverged();
    reject(&s, &["rebase", "topic"], "conflict");
    let state = s.work.join(".cogit/replay-state");
    let plan = fs::read(&state).unwrap();
    let truncated = &plan[..plan.len() - 1];
    fs::write(&state, truncated).unwrap();
    reject(&s, &["rebase", "--continue", "--take", "ours"], "checksum");
    reject(&s, &["rebase", "--abort"], "checksum");
    assert_eq!(fs::read(&state).unwrap(), truncated);
    fs::write(&state, plan).unwrap();
    let before = checkout(&s);
    success(s.cogit().args(["rebase", "--abort"]));
    assert_eq!(checkout(&s), before);
    assert!(!state.exists());
}

#[test]
fn stale_tip_or_different_branch_at_the_same_tip_cannot_resume() {
    let s = diverged();
    success(s.cogit().args(["branch", "other"]));
    let dir = s.work.join(".cogit");
    reject(&s, &["cherry-pick", "topic"], "conflict");
    let plan = fs::read(dir.join("replay-state")).unwrap();
    let resume = ["cherry-pick", "--continue", "--take", "theirs"];
    fs::write(dir.join("HEAD"), "ref: refs/heads/other\n").unwrap();
    reject(&s, &resume, "branch changed");
    fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let root = git(&s, &["rev-parse", "main^"]);
    fs::write(dir.join("refs/heads/main"), format!("{root}\n")).unwrap();
    reject(&s, &resume, "HEAD changed");
    assert_eq!(fs::read(dir.join("replay-state")).unwrap(), plan);
    success(s.cogit().args(["cherry-pick", "--abort"]));
    assert_eq!(head(&s), root);
}

#[test]
fn replay_refuses_untracked_destinations_dirty_files_and_pending_index_changes() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    series(&s, Sandbox::cogit);
    let patch = git(&s, &["rev-parse", "topic^"]);
    let pick = ["cherry-pick", &patch];
    fs::write(s.work.join("extra"), "private\n").unwrap();
    reject(&s, &pick, "untracked");
    fs::remove_file(s.work.join("extra")).unwrap();
    fs::write(s.work.join("note"), "local\n").unwrap();
    reject(&s, &pick, "modified");
    success(s.cogit().args(["add", "note"]));
    reject(&s, &pick, "pending");
    assert!(!s.work.join(".cogit/replay-state").exists());
}

#[test]
fn a_merge_is_neither_a_single_patch_nor_part_of_a_linear_series() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    save(&s, "note", "root\n");
    success(s.cogit().args(["switch", "topic"]));
    save(&s, "extra", "other\n");
    success(s.cogit().args(["switch", "main"]));
    save(&s, "note", "main\n");
    success(s.cogit().args(["merge", "topic"]));
    let merge = head(&s);
    save(&s, "note", "after merge\n");
    reject(&s, &["cherry-pick", &merge], "merge");
    reject(&s, &["rebase", "topic"], "linear");
    assert!(!s.work.join(".cogit/replay-state").exists());
}
