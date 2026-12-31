mod common;
use common::{failure, success, Sandbox};
use std::fs::{self, File};
use std::time::{Duration, UNIX_EPOCH};

fn seeded() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("name"), "old").unwrap();
    success(s.cogit().args(["track", "."]));
    success(s.cogit().args(["save", "base"]));
    s
}

#[test]
fn split_preserves_verified_non_racy_stat_fields() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let path = s.work.join("stable");
    fs::write(&path, "unchanged").unwrap();
    File::open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_600_000_000))
        .unwrap();
    success(s.git().args(["update-index", "--add", "stable"]));
    let flat = fs::read(s.work.join(".cogit/index")).unwrap();
    success(s.cogit().args(["update-index", "--split-index"]));
    let shared = success(s.git().args(["rev-parse", "--shared-index-path"]));
    let shared = std::str::from_utf8(&shared).unwrap().trim();
    assert_eq!(fs::read(s.work.join(shared)).unwrap(), flat);
}

#[test]
fn rewriting_index_does_not_hide_racy_edits_from_git() {
    for args in [
        &["track", "other"][..],
        &["pick", "other"],
        &["write-tree"],
        &["update-index", "--index-version=4"],
        &["update-index", "--split-index"],
    ] {
        let s = seeded();
        let file = s.work.join("name");
        let stamp = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let touch = |path: &std::path::Path| File::open(path).unwrap().set_modified(stamp).unwrap();
        touch(&file);
        success(s.cogit().args(["update-index", "--refresh"]));
        if args[0] == "pick" {
            // The stale stat now lives in the immutable shared base.
            success(s.git().args(["update-index", "--split-index"]));
        }
        touch(&s.work.join(".cogit/index"));
        fs::write(&file, "new").unwrap();
        touch(&file);
        // Ignore ctime to simulate coarse clocks; keep Git from refreshing
        // the very index whose rewrite is under test.
        let status = || {
            success(s.git().args([
                "--no-optional-locks",
                "-c",
                "core.trustctime=false",
                "-c",
                "core.checkStat=minimal",
                "status",
                "--porcelain",
                "-uno",
            ]))
        };
        assert_eq!(status(), b" M name\n");
        fs::write(s.work.join("other"), "other").unwrap();
        success(s.cogit().args(args));
        let out = status();
        assert!(
            out.split(|b| *b == b'\n').any(|line| line == b" M name"),
            "{args:?}: {out:?}"
        );
    }
}

#[test]
fn selective_save_checks_parent_spelling_without_scanning_other_subtrees() {
    let s = seeded();
    let dir = s.work.join("folder");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("note"), "initial").unwrap();
    success(s.cogit().args(["track", "folder"]));
    success(s.cogit().args(["save", "add folder"]));
    fs::rename(&dir, s.work.join("Folder")).unwrap();
    fs::write(s.work.join("Folder/note"), "later").unwrap();
    if dir.exists() {
        failure(s.cogit().args(["save", "wrong", "folder/note"]));
        assert_eq!(
            success(s.git().args(["show", "HEAD:folder/note"])),
            b"initial"
        );
    }
    fs::write(s.work.join("name"), "other").unwrap();
    success(s.cogit().args(["save", "just name", "name"]));
    assert_eq!(success(s.git().args(["show", "HEAD:name"])), b"other");
    assert_eq!(
        success(s.git().args(["show", "HEAD:folder/note"])),
        b"initial"
    );
}

#[test]
fn case_only_rename_does_not_register_two_spellings_of_one_file() {
    let s = seeded();
    let old = s.work.join("name");
    fs::rename(&old, s.work.join("Name")).unwrap();
    if old.exists() {
        fs::write(s.work.join("Name"), "changed").unwrap();
        let index = s.work.join(".cogit/index");
        let before = fs::read(&index).unwrap();
        for args in [
            &["track", "."][..],
            &["pick", "Name"],
            &["status"],
            &["save", "renamed"],
            &["save", "renamed", "name"],
        ] {
            failure(s.cogit().args(args));
            assert_eq!(fs::read(&index).unwrap(), before);
        }
        success(s.cogit().args(["forget", "name"]));
        success(s.cogit().args(["track", "Name"]));
        success(s.cogit().args(["save", "renamed"]));
        assert_eq!(success(s.git().args(["show", "HEAD:Name"])), b"changed");
        assert_eq!(success(s.git().arg("ls-files")), b"Name\n");
    } else {
        fs::write(old, "different").unwrap();
        success(s.cogit().args(["track", "."]));
        assert_eq!(success(s.git().arg("ls-files")), b"Name\nname\n");
    }
}
