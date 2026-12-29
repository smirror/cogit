mod common;

use cogit::object::{blob::Blob, HashKind};
use cogit::repository::Repository;
use common::{failure, interrupt_before_cursor, success, Sandbox};
use std::fs;

fn c(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.cogit().args(args)))
        .unwrap()
        .trim_end()
        .into()
}
fn g(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args)))
        .unwrap()
        .trim_end()
        .into()
}

#[test]
fn publish_recover_and_replay_with_both_hashes_and_ref_backends() {
    for (format, width) in [("sha1", 40), ("sha256", 64)] {
        for refs in ["files", "reftable"] {
            let s = Sandbox::new();
            c(
                &s,
                &["init", "--object-format", format, "--ref-format", refs],
            );
            assert_eq!(g(&s, &["rev-parse", "--show-object-format"]), format);
            assert_eq!(g(&s, &["rev-parse", "--show-ref-format"]), refs);
            let dir = s.work.join(".cogit");
            let file = s.work.join("a");
            fs::write(&file, b"one\0two").unwrap();
            assert_eq!(c(&s, &["hash-object", "a"]), g(&s, &["hash-object", "a"]));
            c(&s, &["track", "a"]);
            let first = c(&s, &["save", "first"]);
            assert_eq!(first.len(), width);
            let cursor = dir.join("operations");
            let before = fs::read(&cursor).unwrap();
            fs::write(&file, b"changed").unwrap();
            let second = c(&s, &["save", "second"]);
            let after = fs::read(&cursor).unwrap();
            assert_eq!(g(&s, &["rev-parse", "HEAD^"]), first);
            interrupt_before_cursor(&s, &before, &after);
            let journal = dir.join("worktree-recovery");
            let original = fs::read(&journal).unwrap();
            let mut damaged = original.clone();
            *damaged.last_mut().unwrap() ^= 1;
            fs::write(&journal, &damaged).unwrap();
            failure(s.cogit().arg("recover"));
            assert_eq!(fs::read(&journal).unwrap(), damaged);
            assert_eq!(fs::read(&cursor).unwrap(), before);
            assert_eq!(fs::read(&file).unwrap(), b"changed");
            fs::write(&journal, original).unwrap();
            c(&s, &["recover"]);
            assert_eq!(fs::read(&cursor).unwrap(), after);
            assert!(!journal.exists());
            c(&s, &["undo"]);
            assert_eq!(g(&s, &["rev-parse", "HEAD"]), first);
            c(&s, &["redo"]);
            assert_eq!(g(&s, &["rev-parse", "HEAD"]), second);
            c(&s, &["tag", "-a", "v1", "-m", "release"]);
            assert_eq!(g(&s, &["rev-parse", "v1^{}"]), second);
            c(&s, &["pack-refs", "--all"]);
            c(&s, &["check", "--full"]);
            g(&s, &["fsck", "--strict"]);
        }
    }
}

#[test]
fn sha256_native_index_shelf_split_graph_midx_gc_and_undo() {
    let s = Sandbox::new();
    // GC intentionally refuses unrelated metadata (Git templates, COMMIT_EDITMSG).
    // Let Git write the actual index, tree, commit and ref without those files.
    c(&s, &["init", "--object-format=sha256"]);
    let file = s.work.join("a");
    fs::write(&file, b"native").unwrap();
    g(&s, &["add", "a"]);
    let tree = g(&s, &["write-tree"]);
    let first = g(&s, &["commit-tree", &tree, "-m", "git"]);
    g(&s, &["update-ref", "-m", "git", "HEAD", &first]);
    assert_eq!(c(&s, &["rev-parse", "HEAD"]), first);
    assert_eq!(c(&s, &["write-tree"]), g(&s, &["rev-parse", "HEAD^{tree}"]));
    c(&s, &["commit-graph", "write", "--split", "--changed-paths"]);
    fs::write(&file, b"next").unwrap();
    let second = c(&s, &["save", "next"]);
    c(&s, &["commit-graph", "write", "--split", "--changed-paths"]);
    c(&s, &["pack"]);
    c(&s, &["multi-pack-index", "write"]);
    fs::write(&file, b"private").unwrap();
    c(&s, &["shelve"]);
    c(&s, &["update-index", "--split-index"]);
    c(&s, &["gc", "--apply"]);
    g(&s, &["multi-pack-index", "verify"]);
    g(&s, &["commit-graph", "verify"]);
    assert_eq!(g(&s, &["rev-parse", "HEAD"]), second);
    assert_eq!(c(&s, &["rev-parse", "HEAD@{1}"]), first);
    c(&s, &["unshelve"]);
    assert_eq!(fs::read(&file).unwrap(), b"private");
    c(&s, &["undo"]);
    assert_eq!(fs::read(&file).unwrap(), b"next");
    c(&s, &["redo"]);
    assert_eq!(fs::read(&file).unwrap(), b"private");
    c(&s, &["check", "--full"]);
    g(&s, &["fsck", "--strict"]);
}

#[test]
fn mixed_pending_merge_cannot_restore_the_index_or_consume_resolution() {
    let s = Sandbox::new();
    c(&s, &["init", "--object-format=sha256"]);
    let file = s.work.join("a");
    fs::write(&file, b"first\n").unwrap();
    c(&s, &["track", "a"]);
    c(&s, &["save", "base"]);
    c(&s, &["switch", "topic"]);
    fs::write(&file, b"topic\n").unwrap();
    let topic = c(&s, &["save", "topic"]);
    c(&s, &["switch", "main"]);
    fs::write(&file, b"ours\n").unwrap();
    let ours = c(&s, &["save", "ours"]);
    failure(s.cogit().args(["merge", "--lines", "topic"]));
    c(&s, &["resolve", "a", "--take", "theirs"]);
    let index = s.work.join(".cogit/index");
    let resolved = fs::read(&index).unwrap();
    let state = s.work.join(".cogit/merge-state");
    let original = fs::read(&state).unwrap();
    let mut json: serde_json::Value =
        serde_json::from_slice(&original[..original.len() - 32]).unwrap();
    json["ready"] = serde_json::Value::String("a".repeat(40));
    let mut wrong = serde_json::to_vec(&json).unwrap();
    wrong.extend(HashKind::Sha256.digest(&wrong).as_bytes());
    fs::write(&state, &wrong).unwrap();
    failure(s.cogit().args(["merge", "--continue"]));
    assert_eq!(fs::read(&index).unwrap(), resolved);
    assert_eq!(fs::read(&state).unwrap(), wrong);
    assert_eq!(g(&s, &["rev-parse", "HEAD"]), ours);
    fs::write(&state, original).unwrap();
    c(&s, &["merge", "--continue"]);
    assert_eq!(g(&s, &["rev-parse", "HEAD^2"]), topic);
    assert_eq!(fs::read(&file).unwrap(), b"topic\n");
    c(&s, &["undo"]);
    assert_eq!(g(&s, &["rev-parse", "HEAD"]), ours);
}

#[test]
fn simultaneous_repositories_never_share_format_or_repair_a_lost_declaration() {
    let a = Sandbox::new();
    let b = Sandbox::new();
    let (legacy, _) = Repository::init(&a.work).unwrap();
    let (wide, _) = Repository::init_with_formats(&b.work, None, Some(HashKind::Sha256)).unwrap();
    let blob = Blob::new(b"same".to_vec());
    let short = legacy.objects().write_blob(&blob).unwrap();
    let long = wide.objects().write_blob(&blob).unwrap();
    assert_eq!(short.kind(), HashKind::Sha1);
    assert_eq!(long.kind(), HashKind::Sha256);
    assert!(legacy.objects().read(&long).is_err());
    assert!(wide.objects().read(&short).is_err());
    for (repo, foreign) in [(&legacy, long), (&wide, short)] {
        use cogit::workspace::Workspace;
        assert!(Workspace::begin(repo)
            .unwrap()
            .save(foreign, Default::default())
            .is_err());
        assert!(Workspace::begin(repo)
            .unwrap()
            .rewrite(Some(foreign), Default::default(), "rewrite")
            .is_err());
        for name in [
            "index",
            "worktree-recovery",
            "operations",
            "refs/heads/main",
        ] {
            assert!(!repo.git_dir().join(name).exists(), "{name}");
        }
        assert!(!fs::read_dir(repo.git_dir()).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"operation-")));
    }
    assert_eq!(legacy.objects().read_blob(&short).unwrap(), blob);
    assert_eq!(wide.objects().read_blob(&long).unwrap(), blob);
    let path = wide.git_dir().join("config");
    fs::write(b.work.join("new"), b"new").unwrap();
    for partial in ["", "[core]\n", "[core]\nrepositoryformatversion = 1\n"] {
        fs::write(&path, partial).unwrap();
        failure(b.cogit().arg("init"));
        failure(b.cogit().args(["hash-object", "-w", "new"]));
        assert_eq!(fs::read_to_string(&path).unwrap(), partial);
    }
    fs::remove_file(&path).unwrap();
    failure(b.cogit().arg("init"));
    assert!(!path.exists());
    assert_eq!(wide.objects().read_blob(&long).unwrap(), blob);
}
