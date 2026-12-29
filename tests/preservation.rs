mod common;
use cogit::{
    index::Tracked,
    object::{blob::Blob, tree::Mode},
    repository::Repository,
    work,
};
use common::{failure, success, Sandbox};
use std::fs;
use std::time::{Duration, SystemTime};

fn fixture() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("a"), b"old").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "root"]));
    s
}

#[test]
fn foreign_stat_tuple_may_describe_filtered_content() {
    let s = fixture();
    success(s.cogit().args(["update-index", "--refresh"]));
    fs::write(s.work.join("a"), b"new\r\n").unwrap();
    success(s.git().args(["-c", "core.autocrlf=true", "add", "a"]));
    assert_eq!(success(s.git().args(["show", ":a"])), b"new\n");
    fs::File::open(s.work.join(".cogit/index"))
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(10))
        .unwrap();
    for receipt in [None, Some(b"bad".as_slice())] {
        if let Some(bytes) = receipt {
            fs::write(s.work.join(".cogit/index-stat.checksum"), bytes).unwrap();
        }
        let out = success(s.cogit().args(["update-index", "--stats"]));
        assert!(String::from_utf8(out).unwrap().contains("reads=1 bytes=5"));
        failure(s.cogit().args(["update-index", "--refresh"]));
        assert_eq!(fs::read(s.work.join("a")).unwrap(), b"new\r\n");
    }
}

#[test]
fn undo_of_deletion_needs_a_complete_old_tree_even_with_empty_index() {
    let s = fixture();
    let id = String::from_utf8(success(s.git().args(["rev-parse", "HEAD:a"]))).unwrap();
    success(s.cogit().args(["forget", "a"]));
    success(s.cogit().args(["save", "delete"]));
    let before = success(s.git().args(["rev-parse", "HEAD"]));
    fs::rename(
        s.work
            .join(format!(".cogit/objects/{}/{}", &id[..2], id[2..].trim())),
        s.work.join("held"),
    )
    .unwrap();
    failure(s.cogit().args(["undo", "--preview"]));
    failure(s.cogit().arg("undo"));
    assert_eq!(success(s.git().args(["rev-parse", "HEAD"])), before);
    assert!(success(s.git().arg("ls-files")).is_empty());
}

#[test]
fn capture_rejects_a_late_replacement_and_never_overwrites_a_previous_capture() {
    let s = fixture();
    let repo = Repository::discover(&s.work).unwrap();
    let entry = Tracked {
        mode: Mode::File,
        id: Blob::new(b"old".to_vec()).object_id(),
        intent: false,
    };
    let slot = s.work.join(".cogit/worktree-capture");
    fs::write(s.work.join("edited"), b"ours").unwrap();
    fs::rename(s.work.join("edited"), s.work.join("a")).unwrap();
    assert!(work::remove(&repo, b"a", entry).is_err());
    assert!(!slot.exists());
    fs::write(&slot, b"earlier").unwrap();
    assert!(work::remove(&repo, b"a", entry).is_err());
    failure(s.cogit().arg("recover"));
    failure(s.cogit().args(["save", "no"]));
    assert_eq!(fs::read(slot).unwrap(), b"earlier");
    assert_eq!(fs::read(s.work.join("a")).unwrap(), b"ours");
}

#[test]
fn two_git_names_must_not_remove_the_selected_physical_file() {
    let s = fixture();
    fs::create_dir(s.work.join("keep")).unwrap();
    fs::write(s.work.join("keep/a"), b"old").unwrap();
    if !s.work.join("Keep/a").exists() {
        return;
    }
    let id = String::from_utf8(success(s.git().args(["rev-parse", "HEAD:a"]))).unwrap();
    for name in ["Keep/a", "keep/a"] {
        success(s.git().args([
            "-c",
            "core.ignorecase=false",
            "update-index",
            "--add",
            "--cacheinfo",
            "100644",
            id.trim(),
            name,
        ]));
    }
    success(s.git().args(["commit", "-m", "case twins"]));
    let before = success(s.git().args(["ls-files", "-t"]));
    assert!(String::from_utf8_lossy(&before).contains("H Keep/a"));
    failure(s.cogit().args(["sparse-checkout", "set", "keep"]));
    assert_eq!(before, success(s.git().args(["ls-files", "-t"])));
    assert_eq!(fs::read(s.work.join("keep/a")).unwrap(), b"old");
}
