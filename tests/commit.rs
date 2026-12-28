mod common;

use cogit::object::commit::{Commit, Signature};
use common::{failure, success, success_with_input, Sandbox};
use std::process::Command;

fn commit_cmd(mut cmd: Command, tree: &str, parents: &[&str]) -> Command {
    cmd.args(["commit-tree", tree])
        .env("GIT_COMMITTER_NAME", "Different Person")
        .env("GIT_COMMITTER_EMAIL", "other@example.org")
        .env("GIT_COMMITTER_DATE", "@1700000000 -0330");
    for id in parents {
        cmd.args(["-p", id]);
    }
    cmd
}

#[test]
fn independent_commit_trees_match_for_root_branch_and_merge() {
    let native = Sandbox::new();
    let ours = Sandbox::new();
    for s in [&native, &ours] {
        success(s.cogit().arg("init"));
    }
    let tree = success_with_input(native.git().arg("mktree"), b"");
    assert_eq!(tree, success_with_input(ours.cogit().arg("mktree"), b""));
    let tree = std::str::from_utf8(&tree).unwrap().trim();
    let create = |parents: &[&str], msg: &[u8]| {
        let id = success_with_input(&mut commit_cmd(native.git(), tree, parents), msg);
        assert_eq!(
            success_with_input(&mut commit_cmd(ours.cogit(), tree, parents), msg),
            id
        );
        let id = std::str::from_utf8(&id).unwrap().trim();
        for (writer, reader) in [(&native, &ours), (&ours, &native)] {
            for flag in ["-p", "-t", "-s"] {
                let args = ["cat-file", flag, id];
                assert_eq!(
                    success(writer.cogit().args(args)),
                    success(reader.git().args(args))
                );
            }
            assert_eq!(
                success(writer.cogit().args(["ls-tree", id])),
                success(reader.git().args(["ls-tree", id]))
            );
        }
        let raw = success(ours.git().args(["cat-file", "commit", id]));
        let commit = Commit::decode(&raw).unwrap();
        assert_eq!(commit.encode(), raw);
        assert_eq!(commit.message(), msg);
        assert!(commit.author().as_str().ends_with(" +0530"));
        assert!(commit.committer().as_str().ends_with(" -0330"));
        assert_eq!(commit.parents().len(), parents.len());
        id.to_owned()
    };
    let root = create(&[], b"title\n\nbody\n\nlast line without newline");
    let left = create(&[&root], b"left\n\n");
    let right = create(&[&root], b"");
    create(&[&left, &right], b"merge\n\nsecond paragraph\n");
    for args in [
        &["-m", "first", "-m", "second\nline"][..],
        &["-m", ""],
        &["-m", "", "-m", "two"],
        &["-m", "one", "-m", ""],
    ] {
        assert_eq!(
            success(commit_cmd(native.git(), tree, &[]).args(args)),
            success(commit_cmd(ours.cogit(), tree, &[]).args(args)),
            "{args:?}"
        );
    }
    assert!(!ours.work.join(".cogit/refs/heads/main").exists());
    failure(
        ours.cogit()
            .args(["commit-tree", tree, "-p", tree, "-m", "bad"]),
    );
    failure(ours.cogit().args(["commit-tree", &root, "-m", "bad"]));
    failure(
        ours.cogit()
            .args(["commit-tree", tree, "-m", "bad"])
            .env_remove("GIT_AUTHOR_EMAIL"),
    );
    failure(
        ours.cogit()
            .args(["commit-tree", tree, "-m", "bad"])
            .env("GIT_AUTHOR_DATE", "999999999999999999999 +0000"),
    );
}

#[test]
fn malformed_headers_dates_and_ids_never_change_identity_silently() {
    for bad in [
        "0 +2400",
        "0 +1260",
        "1 -03",
        "0 0300",
        "-1 +0000",
        "x +0000",
        "9999999999999999999 +0000",
        "1 +é00",
    ] {
        assert!(Signature::new("Test", "a@b", bad).is_err(), "{bad}");
    }
    assert!(Signature::new("Test\ntree x", "a@b", "0 -0000").is_err());
    let tree = "a".repeat(40);
    let valid =
        format!("tree {tree}\nauthor A <a@b> 1 -0000\ncommitter B <b@c> 2 +0045\n\nmessage\n");
    assert_eq!(
        Commit::decode(valid.as_bytes()).unwrap().encode(),
        valid.as_bytes()
    );
    for malformed in [
        valid.replace("\n\n", "\nencoding X\n\n"),
        valid.replace("\n\n", "\n"),
        valid.replace(&tree, "nope"),
        valid.replace(&tree, &"0".repeat(40)),
        valid.replace("author ", "parent invalid\nauthor "),
        valid.replace("committer ", "author "),
        valid.replace("+0045", "-0360"),
    ] {
        assert!(Commit::decode(malformed.as_bytes()).is_err(), "{malformed}");
    }
}
