mod common;
use cogit::object::HashKind::{Sha1, Sha256};
use cogit::repository::Repository;
use common::{failure, success, Sandbox};
use std::fs;

#[test]
fn git_skip_hash_indexes_read_and_rewrite_with_a_real_checksum() {
    for hash in [Sha1, Sha256] {
        let s = Sandbox::new();
        let (repo, _) = Repository::init_with_formats(&s.work, None, Some(hash)).unwrap();
        let path = repo.git_dir().join("index");
        fs::write(s.work.join("a"), "first").unwrap();
        success(s.git().args(["-c", "index.skipHash=true", "add", "a"]));
        let original = fs::read(&path).unwrap();
        assert!(original.ends_with(hash.zero().as_bytes()));
        let args = ["ls-files", "--stage", "-z"];
        let expected = success(s.git().args(args));
        assert_eq!(success(s.cogit().args(args)), expected);
        assert_eq!(fs::read(&path).unwrap(), original);

        fs::write(s.work.join("b"), "second").unwrap();
        success(s.cogit().args(["add", "b"]));
        let rewritten = fs::read(&path).unwrap();
        let (data, trailer) = rewritten.split_at(rewritten.len() - hash.len());
        assert_eq!(trailer, hash.digest(data).as_bytes());
        let staged = success(s.git().args(args));
        assert!(staged.starts_with(&expected) && staged.ends_with(b"\tb\0"));
        assert_eq!(success(s.cogit().args(args)), staged);

        let mut bad_sum = original.clone();
        *bad_sum.last_mut().unwrap() = 1;
        let mut bad_count = original;
        bad_count[11] = 2;
        for bad in [bad_sum, bad_count] {
            fs::write(&path, &bad).unwrap();
            failure(s.cogit().args(args));
            failure(s.cogit().args(["add", "b"]));
            assert_eq!(fs::read(&path).unwrap(), bad);
            assert!(!repo.git_dir().join("index.lock").exists());
        }
    }
}

#[test]
fn git_and_cogit_round_trip_trailing_backslashes() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for value in [r"Alice\", r"Alice\\"] {
        success(s.git().args(["config", "--local", "user.name", value]));
        let expected = format!("{value}\n");
        assert_eq!(
            success(s.cogit().args(["config", "user.name"])),
            expected.as_bytes()
        );
        success(s.cogit().args(["config", "user.name", value]));
        assert_eq!(
            success(s.git().args(["config", "--local", "user.name"])),
            expected.as_bytes()
        );
    }
}

#[test]
fn odd_trailing_backslashes_still_reject_continuations() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for suffix in [r"\", r"\\\"] {
        let text = format!("[user]\nname = Alice{suffix}\nnext = line\n");
        fs::write(s.work.join(".cogit/config"), text).unwrap();
        failure(s.cogit().arg("ls-files"));
    }
}
