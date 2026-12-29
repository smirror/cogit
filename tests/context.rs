mod common;
use common::{failure, success, Sandbox};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn contents(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut tree = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            tree.extend(contents(&p));
        } else {
            tree.insert(p.clone(), fs::read(p).unwrap());
        }
    }
    tree
}

fn context(s: &Sandbox) -> String {
    let before = contents(&s.work);
    let text = String::from_utf8(success(s.cogit().arg("context"))).unwrap();
    assert_eq!(contents(&s.work), before);
    text
}

fn compare(s: &Sandbox, action: &str) {
    let before = contents(&s.work);
    let view = context(s);
    let preview = success(s.cogit().args(["undo", "--preview"]));
    assert_eq!(contents(&s.work), before);
    assert!(
        view.contains(std::str::from_utf8(&preview).unwrap()),
        "{view}"
    );
    assert!(view.contains(&format!("undo {action}\n")), "{view}");
    assert_eq!(success(s.cogit().arg("undo")), preview);
}

#[test]
fn one_read_only_view_covers_saves_switches_shelves_and_restore() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    assert!(context(&s).contains("nothing to undo"));
    let a = s.work.join("a");
    fs::write(&a, "root").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "base"]));
    let parent = String::from_utf8(success(s.git().args(["rev-parse", "HEAD"]))).unwrap();
    fs::write(&a, "next").unwrap();
    success(s.cogit().args(["save", "second", "a"]));
    let text = context(&s);
    assert!(
        text.contains("refs/heads/main")
            && text.contains("second")
            && text.contains(&format!("parent {parent}"))
    );
    compare(&s, "save");
    assert_eq!(
        success(s.git().args(["rev-parse", "HEAD"])),
        parent.as_bytes()
    );
    assert_eq!(fs::read(&a).unwrap(), b"next");
    success(s.cogit().arg("redo"));
    success(s.cogit().args(["switch", "other"]));
    assert!(context(&s).contains("@ refs/heads/other"));
    compare(&s, "switch");
    assert_eq!(
        success(s.git().args(["symbolic-ref", "HEAD"])),
        b"refs/heads/main\n"
    );
    fs::write(&a, "local").unwrap();
    assert!(context(&s).contains(" M a"));
    success(s.cogit().arg("shelve"));
    compare(&s, "shelve");
    assert_eq!(fs::read(&a).unwrap(), b"local");
    success(s.cogit().arg("redo"));
    success(s.cogit().arg("unshelve"));
    compare(&s, "unshelve");
    assert_eq!(fs::read(&a).unwrap(), b"next");
    fs::remove_file(&a).unwrap();
    success(s.cogit().args(["restore", "a"]));
    assert!(context(&s).contains("remove \"a\""));
    compare(&s, "restore");
    assert!(!a.exists());
}

#[test]
fn context_keeps_the_writer_guard_until_working_changes_are_rendered() {
    use cogit::{repository::Repository, workspace};
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let a = s.work.join("a");
    fs::write(&a, "base").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "base"]));
    success(s.cogit().args(["branch", "side"]));
    let repo = Repository::discover(&s.work).unwrap();
    for action in [&["switch", "side"][..], &["save", "competing", "a"]] {
        if action[0] == "save" {
            fs::write(&a, "edited").unwrap();
        }
        let before = contents(&s.work);
        workspace::context(&repo, |_| {
            let output = s.cogit().args(action).output()?;
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains("workspace busy"));
            Ok(Vec::new())
        })
        .unwrap();
        assert_eq!(contents(&s.work), before);
    }
    // Native Git ignores our workspace lock. Reject its late index change.
    let err = workspace::context(&repo, |_| {
        success(s.git().args(["add", "a"]));
        Ok(Vec::new())
    })
    .unwrap_err();
    assert!(err.to_string().contains("changed while reading context"));
    assert_eq!(success(s.git().args(["show", ":a"])), b"edited");
}

#[test]
fn conflicts_are_visible_before_any_write_attempt() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let a = s.work.join("a");
    fs::write(&a, "base").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "base"]));
    success(s.cogit().args(["mv", "a", "b"]));
    for (name, reason) in [
        (".cogit/HEAD.lock", "locked"),
        (".cogit/index.lock", "locked"),
        ("a", "untracked"),
    ] {
        let path = s.work.join(name);
        fs::write(&path, "keep").unwrap();
        let before = contents(&s.work);
        let view = context(&s);
        assert!(
            view.contains("Cannot undo: undo mv") && view.contains(reason),
            "{view}"
        );
        failure(s.cogit().args(["undo", "--preview"]));
        failure(s.cogit().arg("undo"));
        assert_eq!(contents(&s.work), before);
        fs::remove_file(path).unwrap();
    }
    compare(&s, "mv");
    assert_eq!(fs::read(&a).unwrap(), b"base");
}
