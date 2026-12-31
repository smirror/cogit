mod common;
use common::{failure, success, Sandbox};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn init() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    s
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut all = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            all.extend(files(&p));
        } else {
            all.insert(p.clone(), fs::read(p).unwrap());
        }
    }
    all
}

fn check(s: &Sandbox, status: &[u8], expected: &[&str], absent: &[&str]) {
    let before = files(&s.work);
    for cmd in ["status", "st"] {
        assert_eq!(success(s.cogit().arg(cmd)), status);
    }
    for args in [&[][..], &["context"]] {
        let view = String::from_utf8(success(s.cogit().args(args))).unwrap();
        for phrase in expected {
            assert!(view.contains(phrase), "missing {phrase}: {view}");
        }
        for phrase in absent {
            assert!(!view.contains(phrase), "unexpected {phrase}: {view}");
        }
        if !args.is_empty() {
            assert!(view.contains(&format!(
                "Working changes:\n{}",
                std::str::from_utf8(status).unwrap()
            )));
        }
        assert_eq!(files(&s.work), before);
    }
}

#[test]
fn help_distinguishes_when_bytes_are_chosen_and_which_side_changes() {
    let s = Sandbox::new();
    let help = |cmd: &str| String::from_utf8(success(s.cogit().args([cmd, "--help"]))).unwrap();
    assert!(help("save").contains("current bytes"));
    let commit = help("commit");
    assert!(commit.contains("index only") && !commit.contains("README.md"));
    assert!(help("fetch").contains("do not merge or switch"));
    assert!(help("push").contains("Destination branch"));
    assert!(!s.work.join(".cogit").exists());
}

#[test]
fn registration_takes_latest_bytes_and_paths_leave_other_changes_pending() {
    let s = init();
    let w = &s.work;
    fs::write(w.join("note"), "A").unwrap();
    check(
        &s,
        b"?? note\n",
        &["nothing tracked has changed", "cogit track"],
        &["cogit save"],
    );
    success(s.cogit().args(["track", "note"]));
    fs::write(w.join("note"), "B").unwrap();
    fs::write(w.join("other"), "X").unwrap();
    success(s.cogit().args(["track", "other"]));
    fs::write(w.join("local"), "private").unwrap();
    check(
        &s,
        b" A note\n A other\n?? local\n",
        &[
            "current tracked contents",
            "Untracked files stay out",
            "other changes remain pending",
        ],
        &["picked versions"],
    );
    failure(s.cogit().args(["save", "one", "local"]));
    success(s.cogit().args(["save", "one", "note"]));
    assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"B");
    assert_eq!(
        success(s.git().args(["ls-tree", "--name-only", "HEAD"])),
        b"note\n"
    );
    assert_eq!(success(s.cogit().arg("status")), b" A other\n?? local\n");
}

#[test]
fn picked_and_unpicked_edits_are_distinct_even_on_the_same_path() {
    let s = init();
    let w = &s.work;
    fs::write(w.join("other"), "X").unwrap();
    success(s.cogit().args(["track", "other"]));
    success(s.cogit().args(["save", "base"]));
    fs::write(w.join("other"), "Y").unwrap();
    fs::write(w.join("note"), "A").unwrap();
    success(s.cogit().args(["pick", "note"]));
    fs::write(w.join("note"), "B").unwrap();
    fs::write(w.join("local"), "private").unwrap();
    check(
        &s,
        b"AM note\n M other\n?? local\n",
        &[
            "picked versions only",
            "Later edits",
            "diff --cached",
            "path arguments are refused",
        ],
        &["cogit track", "Save all tracked changes"],
    );
    failure(s.cogit().args(["save", "only", "note"]));
    success(s.cogit().args(["save", "picked"]));
    assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"A");
    assert_eq!(success(s.git().args(["show", "HEAD:other"])), b"X");
    assert_eq!(fs::read(w.join("note")).unwrap(), b"B");
    assert_eq!(
        success(s.cogit().arg("status")),
        b" M note\n M other\n?? local\n"
    );
}

#[test]
fn intent_and_real_picks_block_even_a_scoped_save() {
    let s = init();
    fs::write(s.work.join("new"), "registered").unwrap();
    success(s.cogit().args(["track", "new"]));
    fs::write(s.work.join("old"), "picked").unwrap();
    success(s.git().args(["add", "old"]));
    fs::write(s.work.join("old"), "later").unwrap();
    check(
        &s,
        b" A new\nAM old\n",
        &["Save blocked", "cannot be mixed", "diff --cached", "unpick"],
        &["Next save:", "Picked for save"],
    );
    for args in [&["save", "both"][..], &["save", "one", "old"]] {
        failure(s.cogit().args(args));
    }
    assert_eq!(success(s.git().args(["show", ":old"])), b"picked");
}

#[test]
fn missing_registration_is_not_a_deletion_and_forgetting_keeps_the_file() {
    let s = init();
    let p = s.work.join("note");
    fs::write(&p, "A").unwrap();
    success(s.cogit().args(["track", "note"]));
    fs::remove_file(&p).unwrap();
    check(
        &s,
        b" ! note\n",
        &["Save blocked", "cogit forget"],
        &["Next save:"],
    );
    failure(s.cogit().args(["save", "missing"]));
    fs::write(&p, "B").unwrap();
    success(s.cogit().args(["save", "first"]));
    success(s.cogit().args(["forget", "note"]));
    check(
        &s,
        b"D  note\n?? note\n",
        &["Forgotten files", "stay on disk"],
        &["picked versions"],
    );
    success(s.cogit().args(["save", "forget"]));
    assert_eq!(fs::read(p).unwrap(), b"B");
    assert!(success(s.git().args(["ls-tree", "HEAD"])).is_empty());
}

#[test]
fn unfinished_merge_never_offers_to_save_a_resolution_as_an_ordinary_pick() {
    let s = init();
    let p = s.work.join("note");
    fs::write(&p, "base\n").unwrap();
    success(s.cogit().args(["track", "note"]));
    success(s.cogit().args(["save", "base"]));
    for branch in ["topic", "main"] {
        success(s.cogit().args(["switch", branch]));
        fs::write(&p, format!("{branch}\n")).unwrap();
        success(s.cogit().args(["save", branch]));
    }
    failure(s.cogit().args(["merge", "--lines", "topic"]));
    let before = files(&s.work);
    for args in [&[][..], &["context"], &["status"]] {
        let result = s.cogit().args(args).output().unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        let advice = String::from_utf8_lossy(&result.stderr);
        assert!(
            advice.contains("merge") && advice.contains("ls-files -u"),
            "{advice}"
        );
    }
    assert_eq!(files(&s.work), before);
    success(s.cogit().args(["resolve", "note", "--take", "theirs"]));
    let view = String::from_utf8(success(&mut s.cogit())).unwrap();
    assert!(
        view.contains("Save blocked") && !view.contains("Next save:"),
        "{view}"
    );
}

#[test]
fn missing_index_does_not_look_like_an_intentional_removal() {
    let s = init();
    fs::write(s.work.join("note"), "A").unwrap();
    success(s.cogit().args(["track", "note"]));
    success(s.cogit().args(["save", "first"]));
    fs::remove_file(s.work.join(".cogit/index")).unwrap();
    check(
        &s,
        b"D  note\n?? note\n",
        &["Save blocked: missing index", "verified backup"],
        &["Forgotten", "Next save:"],
    );
    failure(s.cogit().args(["save", "oops"]));
    assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"A");
}
