mod common;
use common::{failure, success, Sandbox};
use std::fs;

fn saved_pair() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for name in ["a", "b"] {
        fs::write(s.work.join(name), name).unwrap();
    }
    success(s.cogit().args(["track", "a", "b"]));
    success(s.cogit().args(["save", "pair"]));
    s
}

#[test]
fn historical_restore_must_not_rebuild_only_part_of_a_lost_index() {
    let s = saved_pair();
    let w = &s.work;
    let head = success(s.git().args(["rev-parse", "HEAD"]));
    let cursor = fs::read(w.join(".cogit/operations")).unwrap();
    fs::rename(w.join(".cogit/index"), w.join("index.backup")).unwrap();
    fs::remove_file(w.join("a")).unwrap();
    fs::write(w.join("b"), "local edit").unwrap();
    for args in [
        &["restore", "--from", "HEAD", "a"][..],
        &["unpick", "a"],
        &["pick", "b"],
        &["save", "must fail"],
    ] {
        failure(s.cogit().args(args));
        assert!(!w.join(".cogit/index").exists());
        assert!(!w.join("a").exists());
        assert_eq!(fs::read(w.join("b")).unwrap(), b"local edit");
        assert_eq!(success(s.git().args(["rev-parse", "HEAD"])), head);
        assert_eq!(fs::read(w.join(".cogit/operations")).unwrap(), cursor);
    }
    fs::rename(w.join("index.backup"), w.join(".cogit/index")).unwrap();
    success(s.cogit().args(["restore", "--from", "HEAD", "a"]));
    success(s.cogit().args(["save", "preserve both"]));
    assert_eq!(success(s.git().arg("ls-files")), b"a\nb\n");
    assert_eq!(success(s.git().args(["show", "HEAD:b"])), b"local edit");
}

#[test]
fn native_noncommit_tags_cannot_create_an_irreversible_undo_step() {
    let s = saved_pair();
    let cursor = fs::read(s.work.join(".cogit/operations")).unwrap();
    for (name, target) in [("blob", "HEAD:a"), ("tree", "HEAD^{tree}")] {
        success(s.git().args(["tag", name, target]));
        let id = success(s.git().args(["rev-parse", name]));
        failure(s.cogit().args(["tag", "-d", name]));
        assert_eq!(success(s.git().args(["rev-parse", name])), id);
        assert_eq!(fs::read(s.work.join(".cogit/operations")).unwrap(), cursor);
    }
    success(s.git().args(["tag", "snapshot", "HEAD"]));
    success(s.cogit().args(["tag", "-d", "snapshot"]));
    success(s.cogit().arg("undo"));
    assert_eq!(
        success(s.git().args(["rev-parse", "snapshot"])),
        success(s.git().args(["rev-parse", "HEAD"]))
    );
    success(s.cogit().arg("redo"));
    assert_eq!(success(s.git().arg("tag")), b"blob\ntree\n");
    success(s.git().args(["fsck", "--strict"]));
}

#[test]
fn index_only_shelf_never_adopts_an_untracked_replacement() {
    let s = saved_pair();
    let w = &s.work;
    fs::write(w.join("missing"), "original").unwrap();
    success(s.cogit().args(["track", "missing"]));
    let registered = fs::read(w.join(".cogit/index")).unwrap();
    fs::remove_file(w.join("missing")).unwrap();
    fs::write(w.join("b"), "pending").unwrap();
    success(s.cogit().arg("shelve"));
    let cursor = fs::read(w.join(".cogit/operations")).unwrap();
    fs::write(w.join("missing"), b"untracked\0").unwrap();
    for action in ["unshelve", "undo"] {
        failure(s.cogit().arg(action));
        assert_eq!(success(s.git().arg("ls-files")), b"a\nb\n");
        assert_eq!(fs::read(w.join("missing")).unwrap(), b"untracked\0");
        assert_eq!(fs::read(w.join("b")).unwrap(), b"b");
        assert_eq!(fs::read(w.join(".cogit/operations")).unwrap(), cursor);
    }
    fs::rename(w.join("missing"), w.join("aside")).unwrap();
    success(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(w.join(".cogit/index")).unwrap(), registered);
    assert_eq!(fs::read(w.join("b")).unwrap(), b"pending");
    assert!(!w.join("missing").exists());
    success(s.cogit().arg("undo"));
    fs::rename(w.join("aside"), w.join("missing")).unwrap();
    failure(s.cogit().arg("redo"));
    assert_eq!(success(s.git().arg("ls-files")), b"a\nb\n");
    fs::rename(w.join("missing"), w.join("aside")).unwrap();
    success(s.cogit().arg("redo"));
    assert_eq!(fs::read(w.join(".cogit/index")).unwrap(), registered);
}

#[test]
fn index_only_pick_cannot_mask_a_new_working_edit() {
    let s = saved_pair();
    let a = s.work.join("a");
    fs::write(&a, "picked").unwrap();
    success(s.cogit().args(["pick", "a"]));
    fs::write(&a, "a").unwrap();
    success(s.cogit().arg("shelve"));
    fs::write(&a, "intervening edit").unwrap();
    failure(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(&a).unwrap(), b"intervening edit");
    assert_eq!(success(s.git().args(["show", ":a"])), b"a");
    fs::write(&a, "a").unwrap();
    success(s.cogit().arg("unshelve"));
    assert_eq!(success(s.git().args(["show", ":a"])), b"picked");
}
