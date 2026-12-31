mod common;
use common::{success, success_with_input, Sandbox};
use std::fs;

#[test]
fn checkout_preflights_case_collisions_before_writing_the_journal() {
    for names in [["A", "a"], ["Sub/x", "sub/y"], ["Leaf", "leaf/y"]] {
        let s = Sandbox::new();
        success(s.cogit().arg("init"));
        let path = s.work.join("original");
        fs::write(&path, b"preserve").unwrap();
        let folding = s.work.join("ORIGINAL").exists();
        success(s.cogit().args(["track", "original"]));
        let tip = success(s.cogit().args(["save", "start"]));
        let blob = success(s.git().args(["rev-parse", "HEAD:original"]));
        let blob = std::str::from_utf8(&blob).unwrap().trim();
        let alternate = s.work.join(".cogit/test-index");
        let data = names.map(|p| format!("100644 {blob}\t{p}\n")).concat();
        success_with_input(
            s.git()
                .env("GIT_INDEX_FILE", &alternate)
                .args(["update-index", "--index-info"]),
            data.as_bytes(),
        );
        let tree = success(s.git().env("GIT_INDEX_FILE", alternate).arg("write-tree"));
        let other = success(s.git().args([
            "commit-tree",
            std::str::from_utf8(&tree).unwrap().trim(),
            "-p",
            "HEAD",
            "-m",
            "two names",
        ]));
        success(s.git().args([
            "branch",
            "topic",
            std::str::from_utf8(&other).unwrap().trim(),
        ]));
        let index = || fs::read(s.work.join(".cogit/index")).unwrap();
        let before = index();
        let out = s.cogit().args(["switch", "topic"]).output().unwrap();
        assert!(
            !s.work.join(".cogit/worktree-recovery").exists(),
            "{names:?}: {out:?}"
        );
        if folding {
            assert!(!out.status.success());
            assert!(String::from_utf8_lossy(&out.stderr).contains("collide"));
            assert_eq!(success(s.git().args(["rev-parse", "HEAD"])), tip);
            assert_eq!(index(), before);
            assert_eq!(fs::read(path).unwrap(), b"preserve");
            assert_eq!(fs::read_dir(&s.work).unwrap().count(), 2);
        } else {
            assert!(out.status.success(), "{out:?}");
            assert_eq!(success(s.git().args(["rev-parse", "HEAD"])), other);
            for name in names {
                assert_eq!(fs::read(s.work.join(name)).unwrap(), b"preserve");
            }
        }
    }
}
