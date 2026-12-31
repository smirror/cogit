mod common;

use common::{failure, success, success_with_input, Sandbox};
use std::{fs, process::Command};

fn peer() -> Sandbox {
    let peer = Sandbox::new();
    success(
        peer.git_raw()
            .args(["init", "--bare", "--initial-branch=topic", "."]),
    );
    peer
}

#[test]
fn discovery_separates_unborn_and_named_tips_and_does_not_need_a_checkout() {
    let remote = peer();
    let s = Sandbox::new();
    let list = || success(s.cogit().arg("ls-remote").arg(&remote.work));
    assert_eq!(list(), b"unborn refs/heads/topic\tHEAD\n");
    let tree = success(remote.git_raw().arg("mktree"));
    let id = success(remote.git_raw().args([
        "commit-tree",
        std::str::from_utf8(&tree).unwrap().trim(),
        "-m",
        "root",
    ]));
    success(remote.git_raw().args([
        "update-ref",
        "HEAD",
        std::str::from_utf8(&id).unwrap().trim(),
    ]));
    assert_eq!(
        list(),
        success(
            s.git_raw()
                .args(["ls-remote", "--symref"])
                .arg(&remote.work)
        )
    );
    assert!(!s.work.join(".cogit").exists());
    failure(s.cogit().args(["ls-remote", "local:repo"]));
    success(s.git_raw().arg("init"));
    failure(s.cogit().arg("ls-remote").arg(s.work.join(".git")));
}

fn text(cmd: &mut Command) -> String {
    String::from_utf8(success(cmd)).unwrap().trim().into()
}

fn save(s: &Sandbox, name: &str) -> String {
    fs::write(s.work.join(name), name).unwrap();
    success(s.cogit().args(["track", name]));
    text(s.cogit().args(["save", name]))
}

fn push(s: &Sandbox, remote: &Sandbox) -> Command {
    let mut cmd = s.cogit();
    cmd.arg("push").arg(&remote.work).arg("topic");
    cmd
}

fn fetch(s: &Sandbox, remote: &Sandbox) -> Command {
    let mut cmd = s.cogit();
    cmd.arg("fetch").arg(&remote.work).arg("topic");
    cmd
}

fn seeded() -> (Sandbox, Sandbox) {
    let remote = peer();
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    save(&s, "base");
    success(&mut push(&s, &remote));
    (remote, s)
}

#[test]
fn integrate_deliberately_after_a_concurrent_push_and_retry() {
    let (remote, writer) = seeded();
    let mut client = Sandbox::new();
    success(client.cogit().arg("clone").arg(&remote.work).arg("project"));
    client.work.push("project");
    let private = save(&client, "private");
    let other = save(&writer, "incoming");
    success(&mut push(&writer, &remote));
    let failed = push(&client, &remote).output().unwrap();
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("non-fast-forward"));
    assert_eq!(text(remote.git_raw().args(["rev-parse", "HEAD"])), other);
    failure(remote.git_raw().args(["cat-file", "-t", &private]));
    success(&mut fetch(&client, &remote));
    assert_eq!(text(client.git().args(["rev-parse", "HEAD"])), private);
    assert!(!client.work.join("incoming").exists());
    success(client.cogit().args(["rebase", "refs/remotes/origin/topic"]));
    assert_eq!(text(client.git().args(["rev-parse", "HEAD^"])), other);
    let updated = text(client.git().args(["rev-parse", "HEAD"]));
    success(&mut push(&client, &remote));
    assert_eq!(text(remote.git_raw().args(["rev-parse", "HEAD"])), updated);
    for file in ["base", "incoming", "private"] {
        assert_eq!(
            text(remote.git_raw().args(["show", &format!("HEAD:{file}")])),
            file
        );
    }
    success(client.cogit().args(["check", "--full"]));
    success(client.git().args(["fsck", "--strict"]));
    success(remote.git_raw().args(["fsck", "--strict"]));
}

#[test]
fn fetch_refuses_a_tracking_alias_or_foreign_lock_without_moving_local_heads() {
    let (remote, writer) = seeded();
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let saved = save(&s, "saved");
    let tracking = "refs/remotes/origin/topic";
    success(s.git().args(["symbolic-ref", tracking, "refs/heads/main"]));
    failure(&mut fetch(&s, &remote));
    assert_eq!(
        text(s.git().args(["symbolic-ref", tracking])),
        "refs/heads/main"
    );
    success(s.git().args(["symbolic-ref", "--delete", tracking]));
    success(&mut fetch(&s, &remote));
    let before = text(s.git().args(["rev-parse", tracking]));
    save(&writer, "later");
    success(&mut push(&writer, &remote));
    let lock = s.work.join(".cogit/refs/remotes/origin/topic.lock");
    fs::write(&lock, b"foreign").unwrap();
    failure(&mut fetch(&s, &remote));
    assert_eq!(fs::read(&lock).unwrap(), b"foreign");
    assert_eq!(text(s.git().args(["rev-parse", tracking])), before);
    assert_eq!(text(s.git().args(["rev-parse", "HEAD"])), saved);
    assert_eq!(fs::read(s.work.join("saved")).unwrap(), b"saved");
}

#[test]
fn unsupported_tree_fails_before_installation_or_clone_publication() {
    let remote = peer();
    let blob = success_with_input(
        remote.git_raw().args(["hash-object", "-w", "--stdin"]),
        b"link content",
    );
    let blob = std::str::from_utf8(&blob).unwrap().trim();
    let tree = success_with_input(
        remote.git_raw().arg("mktree"),
        format!("120000 blob {blob}\tlink\n").as_bytes(),
    );
    let tree = std::str::from_utf8(&tree).unwrap().trim();
    let bad = text(
        remote
            .git_raw()
            .args(["commit-tree", tree, "-m", "symlink"]),
    );
    success(remote.git_raw().args(["update-ref", "HEAD", &bad]));
    let s = Sandbox::new();
    failure(s.cogit().arg("clone").arg(&remote.work).arg("copy"));
    assert_eq!(fs::read_dir(&s.work).unwrap().count(), 0);
    success(s.cogit().arg("init"));
    failure(&mut fetch(&s, &remote));
    for id in [blob, tree, &bad] {
        failure(s.git().args(["cat-file", "-t", id]));
    }
    assert!(success(s.git().arg("for-each-ref")).is_empty());
}

#[test]
fn a_push_cannot_follow_a_peer_branch_alias() {
    let (remote, writer) = seeded();
    let old = text(remote.git_raw().args(["rev-parse", "HEAD"]));
    success(
        remote
            .git_raw()
            .args(["symbolic-ref", "refs/heads/review", "refs/heads/topic"]),
    );
    let new = save(&writer, "private");
    let pushed = writer
        .cogit()
        .arg("push")
        .arg(&remote.work)
        .arg("review")
        .output()
        .unwrap();
    assert_eq!(text(remote.git_raw().args(["rev-parse", "HEAD"])), old);
    assert!(!pushed.status.success());
    failure(remote.git_raw().args(["cat-file", "-t", &new]));
    success(
        remote
            .git_raw()
            .args(["symbolic-ref", "refs/heads/review", "refs/heads/absent"]),
    );
    failure(writer.cogit().arg("push").arg(&remote.work).arg("review"));
    failure(
        remote
            .git_raw()
            .args(["rev-parse", "--verify", "refs/heads/absent"]),
    );
}

#[test]
fn case_collision_cannot_poison_the_tracking_namespace() {
    let (remote, writer) = seeded();
    let tip = text(writer.git().args(["rev-parse", "HEAD"]));
    for refs in ["files", "reftable"] {
        let s = Sandbox::new();
        success(s.cogit().arg("init").arg("--ref-format").arg(refs));
        success(&mut fetch(&s, &remote));
        // Use a second peer so the test also covers case-folding filesystems.
        let other = peer();
        success(writer.cogit().arg("push").arg(&other.work).arg("Topic"));
        failure(s.cogit().arg("fetch").arg(&other.work).arg("Topic"));
        assert_eq!(
            text(s.git().args(["rev-parse", "refs/remotes/origin/topic"])),
            tip
        );
        success(s.cogit().args(["check", "--full"]));
        success(s.cogit().args(["gc", "--apply"]));
    }
}

#[test]
fn clone_preserves_case_of_the_advertised_initial_branch() {
    let (remote, writer) = seeded();
    success(remote.git_raw().args(["branch", "-m", "topic", "Main"]));
    let mut s = Sandbox::new();
    success(s.cogit().arg("clone").arg(&remote.work).arg("copy"));
    s.work.push("copy");
    assert_eq!(
        text(s.git().args(["symbolic-ref", "HEAD"])),
        "refs/heads/Main"
    );
    assert_eq!(
        text(s.git().args(["rev-parse", "HEAD"])),
        text(writer.git().args(["rev-parse", "HEAD"]))
    );
}

#[test]
fn partial_or_shallow_peer_is_not_complete_even_at_same_tip() {
    let (remote, writer) = seeded();
    success(
        remote
            .git_raw()
            .args(["config", "remote.archive.promisor", "true"]),
    );
    failure(&mut push(&writer, &remote));
    failure(&mut fetch(&writer, &remote));
    success(
        remote
            .git_raw()
            .args(["config", "--unset", "remote.archive.promisor"]),
    );
    fs::write(
        remote.work.join("shallow"),
        success(remote.git_raw().args(["rev-parse", "HEAD"])),
    )
    .unwrap();
    failure(&mut push(&writer, &remote));
}

#[test]
fn receive_pack_rejection_is_not_reported_as_success() {
    let (remote, writer) = seeded();
    let old = text(remote.git_raw().args(["rev-parse", "HEAD"]));
    save(&writer, "another");
    let lock = remote.work.join("refs/heads/topic.lock");
    fs::write(&lock, b"foreign").unwrap();
    let output = push(&writer, &remote).output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("peer rejected"),
        "{output:?}"
    );
    assert_eq!(fs::read(&lock).unwrap(), b"foreign");
    assert_eq!(text(remote.git_raw().args(["rev-parse", "HEAD"])), old);
}
