mod common;

use common::{failure, success, success_with_input, Sandbox};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

fn native(format: &str) -> Sandbox {
    let s = Sandbox::new();
    success(
        s.git()
            .args(["init", "-b", "main", &format!("--object-format={format}")]),
    );
    for data in ["one", "two"] {
        fs::write(s.work.join("file"), data).unwrap();
        success(s.git().args(["add", "file"]));
        success(s.git().args(["commit", "-m", data]));
    }
    success(s.git().args(["reset", "--hard", "HEAD^"]));
    s
}

const EXPIRE: [&str; 5] = ["reflog", "expire", "HEAD", "--expire=1200000000", "--apply"];

#[test]
fn git_reset_templates_and_local_hooks_survive_maintenance_but_hooks_do_not_travel() {
    for (from, to) in [("sha1", "sha256"), ("sha256", "sha1")] {
        let mut s = native(from);
        let dir = s.work.join(".cogit");
        let hook = dir.join("hooks/post-checkout");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        let script = b"#!/bin/sh\ntouch hook-ran\nexit 1\n";
        fs::write(&hook, script).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let orig = fs::read(dir.join("ORIG_HEAD")).unwrap();
        let blob = success_with_input(
            s.git().args(["hash-object", "-w", "--stdin"]),
            b"fetch only",
        );
        let fetch = format!(
            "{}\t\tnative\n{}\tnot-for-merge\tother\n",
            String::from_utf8(orig.clone()).unwrap().trim(),
            String::from_utf8(blob.clone()).unwrap().trim()
        );
        fs::write(dir.join("FETCH_HEAD"), &fetch).unwrap();
        success(s.cogit().arg("gc"));
        success(s.cogit().args(EXPIRE));
        success(s.cogit().args(["gc", "--apply"]));
        assert_eq!(
            success(
                s.git()
                    .args(["cat-file", "blob", String::from_utf8(blob).unwrap().trim()])
            ),
            b"fetch only"
        );
        let dest = s.work.with_file_name("converted");
        success(
            s.cogit()
                .args(["convert", &format!("--object-format={to}")])
                .arg(&dest),
        );
        assert_eq!(fs::read(&hook).unwrap(), script);
        assert_eq!(fs::read(dir.join("ORIG_HEAD")).unwrap(), orig);
        assert_eq!(fs::read_to_string(dir.join("FETCH_HEAD")).unwrap(), fetch);
        assert!(!s.work.join("hook-ran").exists());
        s.work = dest;
        assert!(!s.work.join(".cogit/hooks/post-checkout").exists());
        assert_eq!(success(s.git().args(["show", "ORIG_HEAD:file"])), b"two");
        let fetch = fs::read_to_string(s.work.join(".cogit/FETCH_HEAD")).unwrap();
        assert_eq!(
            success(s.git().args([
                "cat-file",
                "blob",
                fetch.lines().nth(1).unwrap().split('\t').next().unwrap()
            ])),
            b"fetch only"
        );
        success(s.git().args(["fsck", "--strict"]));
    }
}

#[test]
fn native_roots_fail_closed_and_hooks_cannot_escape() {
    let s = native("sha1");
    let dir = s.work.join(".cogit");
    let orig = dir.join("ORIG_HEAD");
    let old = fs::read(&orig).unwrap();
    let refuse = || {
        failure(s.cogit().args(["gc", "--apply"]));
        failure(s.cogit().args(EXPIRE));
        failure(
            s.cogit()
                .args(["convert", "--object-format=sha256", "../out"]),
        );
        assert!(!s.work.with_file_name("out").exists());
    };
    for bad in [
        "broken\n".to_string(),
        format!("{}\n", "a".repeat(40)),
        format!("{}\n", "0".repeat(40)),
        String::from_utf8(old.repeat(2)).unwrap(),
    ] {
        fs::write(&orig, bad).unwrap();
        refuse();
    }
    fs::write(orig, old).unwrap();
    fs::create_dir_all(dir.join("hooks")).unwrap();
    symlink(dir.join("config"), dir.join("hooks/pre-commit")).unwrap();
    refuse();
}

fn saved() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("file"), "one").unwrap();
    success(s.cogit().args(["track", "file"]));
    success(s.cogit().args(["save", "one"]));
    s
}

#[test]
fn git_rewrite_and_missing_graph_do_not_make_a_receipt_authoritative() {
    let s = saved();
    let dir = s.work.join(".cogit");
    success(s.cogit().args(["commit-graph", "write"]));
    let receipt = fs::read(dir.join("commit-graph.checksum")).unwrap();
    fs::write(s.work.join("file"), "two").unwrap();
    success(s.cogit().args(["save", "two"]));
    success(
        s.git()
            .args(["commit-graph", "write", "--reachable", "--changed-paths"]),
    );
    let path = dir.join("objects/info/commit-graph");
    assert!(!fs::read(&path).unwrap().ends_with(&receipt));
    success(s.cogit().args(["gc", "--apply"]));
    success(s.git().args(["commit-graph", "verify"]));
    fs::remove_file(path).unwrap();
    success(s.cogit().arg("gc"));
}

#[test]
fn explicit_rebuild_recovers_bad_headers_receipts_and_split_manifests() {
    let s = saved();
    let dir = s.work.join(".cogit");
    let graph = dir.join("objects/info/commit-graph");
    let chain = dir.join("objects/info/commit-graphs/commit-graph-chain");
    success(s.cogit().args(["commit-graph", "write"]));
    for bytes in [b"".as_slice(), b"CGPH", b"bad header"] {
        fs::write(&graph, bytes).unwrap();
        fs::write(dir.join("commit-graph.checksum"), b"bad").unwrap();
        failure(s.cogit().arg("gc"));
        failure(s.cogit().args(["commit-graph", "verify"]));
        success(s.cogit().args(["commit-graph", "write"]));
        success(s.git().args(["commit-graph", "verify"]));
        success(s.cogit().arg("gc"));
    }
    let old = fs::read(&graph).unwrap();
    success(s.cogit().args(["commit-graph", "write", "--split"]));
    fs::write(&graph, old).unwrap(); // stopped just before retiring the single name
    success(s.cogit().arg("gc"));
    fs::remove_file(graph).unwrap();
    fs::remove_file(&chain).unwrap(); // layer installed before publishing manifest
    success(s.cogit().arg("gc"));
    fs::write(&chain, "truncated").unwrap();
    failure(s.cogit().args(["commit-graph", "write", "--split"]));
    success(s.cogit().args(["commit-graph", "write", "--split=replace"]));
    success(s.git().args(["commit-graph", "verify"]));
    success(s.cogit().arg("gc"));
}

#[test]
fn split_repair_preserves_damaged_bytes_even_when_new_layer_needs_the_same_name() {
    use sha2::{Digest, Sha256};
    let s = saved();
    let dir = s.work.join(".cogit");
    let split = dir.join("objects/info/commit-graphs");
    let chain = split.join("commit-graph-chain");
    let replace = ["commit-graph", "write", "--split=replace"];
    success(s.cogit().args(replace));
    let manifest = fs::read_to_string(&chain).unwrap();
    let path = split.join(format!("graph-{}.graph", manifest.trim()));
    let original = fs::read(&path).unwrap();
    let damaged = b"truncated content";
    fs::write(&path, damaged).unwrap();
    failure(s.cogit().args(["gc", "--apply"]));
    failure(s.cogit().args(["commit-graph", "write", "--split"]));
    let backup = dir.join(format!(
        "commit-graph-damaged-{}",
        hex::encode(Sha256::digest(damaged))
    ));
    fs::write(&backup, "mine").unwrap();
    failure(s.cogit().args(replace));
    assert_eq!(fs::read(&backup).unwrap(), b"mine");
    assert_eq!(fs::read(&path).unwrap(), damaged);
    fs::remove_file(&backup).unwrap();
    success(s.cogit().args(replace));
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read_to_string(&chain).unwrap(), manifest);
    success(s.cogit().args(["gc", "--apply"]));
    assert_eq!(fs::read(&backup).unwrap(), damaged);
    success(s.git().args(["commit-graph", "verify"]));
    fs::remove_file(&path).unwrap();
    symlink(&backup, &path).unwrap();
    failure(s.cogit().args(replace));
    assert_eq!(fs::read_link(&path).unwrap(), backup);
    fs::remove_file(&path).unwrap();
    success(s.cogit().args(replace));
    success(s.cogit().args(["commit-graph", "verify", "--split"]));
}

#[test]
fn native_direct_root_can_be_the_only_owner_of_a_blob() {
    let s = saved();
    let id = success_with_input(s.git().args(["hash-object", "-w", "--stdin"]), b"only copy");
    let oid = std::str::from_utf8(&id).unwrap().trim();
    success(s.git().args(["update-ref", "ORIG_HEAD", oid]));
    let fetch = s.work.join(".cogit/FETCH_HEAD");
    fs::write(&fetch, format!("{oid}\t\tok\n{oid}\tbad\tbad\n")).unwrap();
    failure(s.cogit().args(["gc", "--apply"]));
    fs::remove_file(fetch).unwrap();
    success(s.cogit().args(["gc", "--apply"]));
    assert_eq!(
        success(s.git().args(["cat-file", "blob", "ORIG_HEAD"])),
        b"only copy"
    );
}

#[test]
fn split_repair_keeps_valid_prefix_and_quarantines_unusable_dependents() {
    let s = saved();
    let dir = s.work.join(".cogit/objects/info/commit-graphs");
    for data in ["two", "three", "four"] {
        fs::write(s.work.join("file"), data).unwrap();
        success(s.cogit().args(["save", data]));
        success(s.cogit().args(["commit-graph", "write", "--split"]));
    }
    let manifest = fs::read_to_string(dir.join("commit-graph-chain")).unwrap();
    let layers: Vec<_> = manifest
        .lines()
        .map(|id| dir.join(format!("graph-{id}.graph")))
        .collect();
    let prefix = fs::read(&layers[0]).unwrap();
    fs::write(&layers[1], b"broken").unwrap();
    failure(s.cogit().arg("gc"));
    success(s.cogit().args(["commit-graph", "write", "--split=replace"]));
    assert_eq!(fs::read(&layers[0]).unwrap(), prefix);
    success(s.cogit().args(["gc", "--apply"]));
    success(s.git().args(["commit-graph", "verify"]));
}
