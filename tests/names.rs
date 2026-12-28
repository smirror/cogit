mod common;
use common::{failure, success, Sandbox};
use std::fs;
fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("a"), "one\n").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "root"]));
    s
}
#[test]
fn tags_and_diff_resolve_names_with_git() {
    let s = setup();
    let root = success(s.git().args(["rev-parse", "HEAD"]));
    success(s.cogit().args(["tag", "v1"]));
    failure(s.cogit().args(["branch", "v1"]));
    failure(s.cogit().args(["tag", "main"]));
    failure(s.cogit().args(["tag", "v1"]));
    failure(s.cogit().args(["tag", "-d"]));
    fs::write(s.work.join("a"), "two\n").unwrap();
    success(s.cogit().args(["save", "another"]));
    success(s.cogit().args(["tag", "copy", "v1"]));
    assert_eq!(success(s.cogit().arg("tag")), success(s.git().arg("tag")));
    assert_eq!(success(s.cogit().args(["rev", "v1"])), root);
    assert_eq!(success(s.git().args(["rev-parse", "copy"])), root);
    fs::write(s.work.join("a"), "three\n").unwrap();
    fs::write(s.work.join("private"), "keep").unwrap();
    let diff = String::from_utf8(success(s.cogit().args(["diff", "v1"]))).unwrap();
    assert!(diff.contains("-one\n+three\n") && !diff.contains("private"));
    assert_eq!(
        success(s.cogit().args(["diff", "--name-status", "main"])),
        b"M\ta\n"
    );
    success(s.cogit().args(["tag", "-d", "copy"]));
    assert_eq!(success(s.git().arg("tag")), b"v1\n");
}
#[test]
fn rename_delete_and_merge_graph() {
    let s = setup();
    let root = success(s.cogit().args(["rev", "HEAD"]));
    success(s.cogit().args(["switch", "topic"]));
    fs::write(s.work.join("a"), "topic").unwrap();
    success(s.cogit().args(["save", "right"]));
    success(s.cogit().args(["branch", "-m", "topic", "new"]));
    assert_eq!(
        success(s.git().args(["symbolic-ref", "HEAD"])),
        b"refs/heads/new\n"
    );
    failure(s.cogit().args(["branch", "-d", "new"]));
    failure(s.cogit().args(["branch", "-m", "new", "main"]));
    success(s.cogit().args(["switch", "main"]));
    failure(s.cogit().args(["branch", "-d", "new"]));
    fs::write(s.work.join("b"), "main").unwrap();
    success(s.cogit().args(["track", "b"]));
    success(s.cogit().args(["save", "left"]));
    success(s.cogit().args(["merge", "new"]));
    let graph = String::from_utf8(success(s.cogit().args(["log", "--graph"]))).unwrap();
    assert!(
        graph.contains("|\\")
            && graph.contains("left")
            && graph.contains("right")
            && graph.contains(String::from_utf8(root).unwrap().trim())
    );
    assert_eq!(graph.lines().filter(|line| line.contains('*')).count(), 4);
    success(s.cogit().args(["branch", "-m", "new", "old"]));
    success(s.cogit().args(["branch", "-d", "old"]));
    assert_eq!(success(s.cogit().arg("branch")), b"* main\n");
    success(s.git().args(["fsck", "--strict"]));
}
#[test]
fn locks_and_collisions_do_not_remove_names() {
    let s = setup();
    success(s.cogit().args(["branch", "side"]));
    success(s.cogit().args(["tag", "v1"]));
    for (name, args) in [
        ("HEAD.lock", vec!["branch", "-m", "main", "new"]),
        ("refs/heads/new.lock", vec!["branch", "-m", "side", "new"]),
        ("refs/heads/side.lock", vec!["branch", "-d", "side"]),
        ("refs/tags/v1.lock", vec!["tag", "-d", "v1"]),
    ] {
        let lock = s.work.join(".cogit").join(name);
        fs::write(&lock, "busy").unwrap();
        failure(s.cogit().args(args));
        assert_eq!(fs::read(&lock).unwrap(), b"busy");
        fs::remove_file(lock).unwrap();
    }
    failure(s.cogit().args(["branch", "-m", "main", "v1"]));
    failure(s.cogit().args(["branch", "-d"]));
    assert_eq!(success(s.cogit().arg("branch")), b"* main\n  side\n");
    assert_eq!(success(s.cogit().arg("tag")), b"v1\n");
}
