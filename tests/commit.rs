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
fn generated_identities_match_git_without_rewriting_stored_headers() {
    let native = Sandbox::new();
    let ours = Sandbox::new();
    for s in [&native, &ours] {
        success(s.cogit().arg("init"));
    }
    let tree = success_with_input(native.git().arg("mktree"), b"");
    assert_eq!(tree, success_with_input(ours.cogit().arg("mktree"), b""));
    let tree = std::str::from_utf8(&tree).unwrap().trim();
    for (name, email, committer, date) in [
        ("Alice Jr.", "a@example.com", "Bob", "@1700000000 -0330"),
        (",Alice:", "a@example.com", "Bob", "@1700000000 -0330"),
        (
            "\"Alice\"",
            "'a@example.org;",
            " :Bob, ",
            "@1700000000 +0530",
        ),
        ("A. O'Neil", "a.b@example.org", "Jr.", "@1700000000 -0000"),
        (
            "\\A: B\\",
            "a@example.org",
            "B; C",
            "2000-01-02T03:04:05-00:30",
        ),
    ] {
        let create = |mut cmd: Command| {
            success(
                cmd.args(["commit-tree", tree, "-m", "subject"])
                    .env("GIT_AUTHOR_NAME", name)
                    .env("GIT_AUTHOR_EMAIL", email)
                    .env("GIT_AUTHOR_DATE", date)
                    .env("GIT_COMMITTER_NAME", committer),
            )
        };
        let expected = create(native.git());
        assert_eq!(
            create(ours.cogit()),
            expected,
            "{name:?}, {committer:?}, {date}"
        );
        let id = std::str::from_utf8(&expected).unwrap().trim();
        let args = ["cat-file", "-p", id];
        let bytes = success(native.git().args(args));
        assert_eq!(success(ours.cogit().args(args)), bytes);
        assert_eq!(
            success(native.cogit().args(args)),
            success(ours.git().args(args))
        );
    }
    for bad in ["", ",;:", "A\nB", "A<B>"] {
        failure(
            ours.cogit()
                .args(["commit-tree", tree, "-m", "bad"])
                .env("GIT_AUTHOR_NAME", bad),
        );
    }
    // Object decoding must not apply the command's identity cleanup a second time.
    let raw = format!(
        "tree {tree}\nauthor ,Alice: <a@b> 1 -0000\ncommitter Alice Jr. <b@c> 2 +0530\n\noriginal"
    );
    let id = success_with_input(
        native
            .git()
            .args(["hash-object", "-w", "-t", "commit", "--stdin"]),
        raw.as_bytes(),
    );
    let id = std::str::from_utf8(&id).unwrap().trim();
    assert_eq!(
        success(native.cogit().args(["cat-file", "-p", id])),
        raw.as_bytes()
    );
}

fn object_files(s: &Sandbox) -> std::collections::BTreeSet<std::path::PathBuf> {
    std::fs::read_dir(s.work.join(".cogit/objects"))
        .unwrap()
        .flat_map(|dir| std::fs::read_dir(dir.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .collect()
}

#[test]
fn new_messages_must_be_git_utf8_but_stored_bytes_are_preserved() {
    use std::io::Write;
    use std::process::Stdio;
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let tree = success_with_input(s.cogit().arg("mktree"), b"");
    let tree = std::str::from_utf8(&tree).unwrap().trim();
    let args = ["commit-tree", tree];
    let valid = "日本語\n\n📁".as_bytes();
    assert_eq!(
        success_with_input(s.cogit().args(args), valid),
        success_with_input(s.git().args(args), valid)
    );
    let before = object_files(&s);
    for msg in [
        b"bad\xff".as_slice(),
        b"\x80",
        b"\xf0\x9f",
        "\u{ffff}".as_bytes(),
        "\u{1fffe}".as_bytes(),
    ] {
        let mut child = s
            .cogit()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(msg).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            !result.status.success() && result.stdout.is_empty(),
            "{msg:?}: {result:?}"
        );
        assert!(String::from_utf8_lossy(&result.stderr).contains("UTF-8"));
        assert_eq!(object_files(&s), before);
    }
    failure(s.cogit().args(["commit-tree", tree, "-m", "\u{fffe}"]));
    failure(
        s.cogit()
            .args(["commit-tree", tree, "-m", "test"])
            .env("GIT_AUTHOR_NAME", "A\u{ffff}"),
    );
    // Write an existing Git object directly, bypassing commit-tree's recoding.
    let mut raw =
        format!("tree {tree}\nauthor A <a@b> 1 +0000\ncommitter B <b@c> 2 +0000\n\n").into_bytes();
    raw.extend_from_slice(b"preserve\xff");
    let id = success_with_input(
        s.git()
            .args(["hash-object", "-w", "-t", "commit", "--stdin"]),
        &raw,
    );
    let id = std::str::from_utf8(&id).unwrap().trim();
    assert_eq!(success(s.cogit().args(["cat-file", "-p", id])), raw);
}

#[test]
fn reject_leap_seconds_instead_of_aliasing_the_preceding_second() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let tree = success_with_input(s.cogit().arg("mktree"), b"");
    let tree = std::str::from_utf8(&tree).unwrap().trim();
    let args = ["commit-tree", tree, "-m", "timestamp"];
    for role in ["GIT_AUTHOR_DATE", "GIT_COMMITTER_DATE"] {
        let good = "2000-01-02T03:04:59Z";
        assert_eq!(
            success(s.cogit().args(args).env(role, good)),
            success(s.git().args(args).env(role, good))
        );
        let before = object_files(&s);
        for date in [
            "2000-01-02T03:04:60Z",
            "2000-01-02T03:04:60.1+05:30",
            "2000-01-02T03:04:61Z",
            "2000-02-30T03:04:59Z",
            "invalid",
        ] {
            failure(s.cogit().args(args).env(role, date));
            assert_eq!(object_files(&s), before);
        }
    }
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
