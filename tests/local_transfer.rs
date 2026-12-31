mod common;

use common::{failure, success, success_with_input, Sandbox};
use std::fs;
use std::process::Command;

fn text(cmd: &mut Command) -> String {
    String::from_utf8(success(cmd)).unwrap().trim_end().into()
}

fn bare(hash: &str) -> Sandbox {
    let peer = Sandbox::new();
    success(peer.git_raw().args([
        "init",
        "--bare",
        "--initial-branch=trunk",
        &format!("--object-format={hash}"),
        ".",
    ]));
    peer
}

fn history(peer: &Sandbox) -> String {
    // Similar but nontrivial blobs give upload-pack plenty of delta candidates.
    let base: String = (0..1024).map(|i| format!("line {i:04}\n")).collect();
    let mut stream = String::new();
    for i in 0..24 {
        let body = format!("{base}revision {i}\n");
        stream.push_str(&format!(
            "commit refs/heads/trunk\ncommitter Test <test@example.com> 1000000000 +0000\ndata 4\nsave\nM 100644 inline note\ndata {}\n{body}\n\n",
            body.len()
        ));
    }
    success_with_input(
        peer.git_raw().args(["fast-import", "--quiet"]),
        stream.as_bytes(),
    );
    success(peer.git_raw().args(["repack", "-adf"]));
    text(peer.git_raw().args(["rev-parse", "HEAD"]))
}

fn clone(peer: &Sandbox, options: &[&str]) -> Sandbox {
    let mut s = Sandbox::new();
    success(
        s.cogit()
            .arg("clone")
            .arg(&peer.work)
            .arg("copy")
            .args(options),
    );
    s.work.push("copy");
    s
}

fn check(s: &Sandbox, peer: &Sandbox) {
    assert!(success(s.git().arg("remote")).is_empty());
    success(s.cogit().args(["check", "--full"]));
    success(s.git().args(["fsck", "--strict"]));
    success(peer.git_raw().args(["fsck", "--strict"]));
}

#[test]
fn discover_clone_and_fetch_packed_history_without_pulling() {
    for hash in ["sha1", "sha256"] {
        for refs in ["files", "reftable"] {
            let peer = bare(hash);
            let tip = history(&peer);
            let old = text(peer.git_raw().args(["rev-parse", "HEAD~4"]));
            success(
                peer.git_raw()
                    .args(["update-ref", "refs/heads/trunk", &old]),
            );
            success(peer.git_raw().args(["branch", "side", "HEAD^"]));
            success(peer.git_raw().args(["tag", "ignored"]));
            let client = Sandbox::new();
            assert_eq!(
                success(client.cogit().arg("ls-remote").arg(&peer.work)),
                success(
                    client
                        .git_raw()
                        .args(["ls-remote", "--symref"])
                        .arg(&peer.work)
                        .args(["HEAD", "refs/heads/*"])
                )
            );
            let s = clone(&peer, &["--ref-format", refs]);
            assert_eq!(
                text(s.git().args(["rev-parse", "--show-object-format"])),
                hash
            );
            assert_eq!(text(s.git().args(["rev-parse", "--show-ref-format"])), refs);
            assert_eq!(
                fs::read(s.work.join("note")).unwrap(),
                success(peer.git_raw().args(["show", "HEAD:note"]))
            );
            success(s.cogit().args(["gc", "--apply"]));

            let note = s.work.join("note");
            fs::write(&note, "staged").unwrap();
            success(s.git().args(["add", "note"]));
            fs::write(&note, "unstaged").unwrap();
            let index = s.work.join(".cogit/index");
            let before = fs::read(&index).unwrap();
            let tracking = "refs/remotes/origin/trunk";
            let other_refs = || {
                text(
                    s.git()
                        .args(["for-each-ref", &format!("--exclude={tracking}")]),
                )
            };
            let unchanged = other_refs();
            let fetch = || {
                let mut cmd = s.cogit();
                cmd.arg("fetch").arg(&peer.work).arg("trunk");
                cmd
            };
            success(&mut fetch());
            assert_eq!(text(s.git().args(["rev-parse", tracking])), old);
            success(
                peer.git_raw()
                    .args(["update-ref", "refs/heads/trunk", &tip]),
            );
            for _ in 0..2 {
                success(&mut fetch());
                assert_eq!(text(s.git().args(["rev-parse", tracking])), tip);
            }
            success(
                peer.git_raw()
                    .args(["update-ref", "refs/heads/trunk", &old]),
            );
            failure(&mut fetch());
            assert_eq!(text(s.git().args(["rev-parse", tracking])), tip);
            assert_eq!(other_refs(), unchanged);
            assert_eq!(
                text(s.git().args(["symbolic-ref", "HEAD"])),
                "refs/heads/trunk"
            );
            assert_eq!(text(s.git().args(["rev-parse", "HEAD"])), old);
            assert_eq!(fs::read(index).unwrap(), before);
            assert_eq!(fs::read(note).unwrap(), b"unstaged");
            success(s.cogit().args(["gc", "--apply"]));
            assert_eq!(
                success(s.git().args(["show", &format!("{tracking}:note")])),
                success(peer.git_raw().args(["show", &format!("{tip}:note")]))
            );
            check(&s, &peer);
        }
    }
}

#[test]
fn unborn_clone_and_push_only_the_named_history() {
    for hash in ["sha1", "sha256"] {
        for refs in ["files", "reftable"] {
            let peer = bare(hash);
            let client = Sandbox::new();
            let listing = text(client.cogit().arg("ls-remote").arg(&peer.work));
            assert!(
                listing.contains("unborn")
                    && listing.contains("HEAD")
                    && listing.contains("refs/heads/trunk"),
                "{listing}"
            );
            let s = clone(&peer, &["--ref-format", refs]);
            assert_eq!(
                text(s.git().args(["symbolic-ref", "HEAD"])),
                "refs/heads/trunk"
            );
            assert!(success(s.git().arg("for-each-ref")).is_empty());
            assert_eq!(
                text(s.git().args(["rev-parse", "--show-object-format"])),
                hash
            );
            let note = s.work.join("note");
            fs::write(&note, "one").unwrap();
            success(s.cogit().args(["track", "note"]));
            let first = text(s.cogit().args(["save", "first"]));
            let push = |name: &str| success(s.cogit().arg("push").arg(&peer.work).arg(name));
            push("trunk");
            assert_eq!(text(peer.git_raw().args(["rev-parse", "HEAD"])), first);
            fs::write(&note, "two").unwrap();
            let second = text(s.cogit().args(["save", "second"]));
            fs::write(&note, "private shelf").unwrap();
            let shelf = text(s.git().args(["hash-object", "note"]));
            success(s.cogit().arg("shelve"));
            success(s.cogit().args(["gc", "--apply"]));
            let dangling = success_with_input(
                s.git().args(["hash-object", "-w", "--stdin"]),
                b"private garbage",
            );
            let dangling = std::str::from_utf8(&dangling).unwrap().trim();
            push("review");
            assert_eq!(text(peer.git_raw().args(["rev-parse", "review"])), second);
            assert_eq!(text(peer.git_raw().args(["rev-parse", "HEAD"])), first);
            for _ in 0..2 {
                push("trunk");
                assert_eq!(text(peer.git_raw().args(["rev-parse", "HEAD"])), second);
            }
            for oid in [shelf.as_str(), dangling] {
                success(s.git().args(["cat-file", "-e", oid]));
                failure(peer.git_raw().args(["cat-file", "-t", oid]));
            }
            success(s.cogit().arg("unshelve"));
            assert_eq!(fs::read(note).unwrap(), b"private shelf");
            check(&s, &peer);
        }
    }
}

#[test]
fn clone_requires_a_known_branch_and_a_new_destination() {
    let peer = bare("sha1");
    let tip = history(&peer);
    let s = Sandbox::new();
    failure(
        s.cogit()
            .arg("clone")
            .arg(&peer.work)
            .args(["bad", "--branch", "absent"]),
    );
    fs::create_dir(s.work.join("existing")).unwrap();
    failure(s.cogit().arg("clone").arg(&peer.work).arg("existing"));
    assert_eq!(fs::read_dir(s.work.join("existing")).unwrap().count(), 0);
    success(
        peer.git_raw()
            .args(["symbolic-ref", "HEAD", "refs/heads/missing"]),
    );
    failure(s.cogit().arg("clone").arg(&peer.work).arg("unknown"));
    let copy = clone(&peer, &["--branch", "trunk"]);
    assert_eq!(text(copy.git().args(["rev-parse", "HEAD"])), tip);
    assert_eq!(
        text(copy.git().args(["symbolic-ref", "HEAD"])),
        "refs/heads/trunk"
    );
}

#[test]
fn incompatible_hashes_cannot_exchange_refs() {
    let a = bare("sha1");
    let b = bare("sha256");
    history(&a);
    history(&b);
    for (source, peer) in [(&a, &b), (&b, &a)] {
        let s = clone(source, &[]);
        let local = success(s.git().arg("for-each-ref"));
        let remote = success(peer.git_raw().arg("for-each-ref"));
        failure(s.cogit().arg("fetch").arg(&peer.work).arg("trunk"));
        failure(s.cogit().arg("push").arg(&peer.work).arg("new"));
        assert_eq!(success(s.git().arg("for-each-ref")), local);
        assert_eq!(success(peer.git_raw().arg("for-each-ref")), remote);
        check(&s, peer);
    }
}
