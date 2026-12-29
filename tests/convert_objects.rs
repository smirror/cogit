mod common;

use common::{failure, success, success_with_input, Sandbox};

const WHO: &str = "A Person <a@example.com> 946782245 -0000";

fn write(s: &Sandbox, kind: &str, body: &[u8]) -> String {
    let out = success_with_input(
        s.git().args(["hash-object", "-w", "-t", kind, "--stdin"]),
        body,
    );
    String::from_utf8(out).unwrap().trim().to_owned()
}

// Build the expected graph independently with Git in each native format.
// Literal source IDs in names, messages and blob contents must not be translated.
fn fixture(s: &Sandbox, literal: &str) {
    let blob = write(s, "blob", format!("\0{literal}").as_bytes());
    let mut file = format!("100755 {literal}\0").into_bytes();
    file.extend(hex::decode(&blob).unwrap());
    let subtree = write(s, "tree", &file);
    let mut dir = b"40000 dir\0".to_vec();
    dir.extend(hex::decode(subtree).unwrap());
    let tree = write(s, "tree", &dir);
    let commit = |parents: &str, subject: &str| {
        let mut body = format!("tree {tree}\n{parents}author {WHO}\ncommitter B <b@example.com> 946782246 +0530\n\n{subject}\nparent {literal}\n").into_bytes();
        body.push(0xff);
        write(s, "commit", &body)
    };
    let left = commit("", "left");
    let right = commit("", "right");
    let merge = commit(&format!("parent {right}\nparent {left}\n"), "merge");
    let tag = |id: &str, kind: &str, name: &str| {
        let mut body =
            format!("object {id}\ntype {kind}\ntag {name}\ntagger {WHO}\n\nobject {literal}\n")
                .into_bytes();
        body.push(0xfe);
        write(s, "tag", &body)
    };
    let inner = tag(&merge, "commit", "inner");
    let outer = tag(&inner, "tag", "outer");
    let orphan = write(s, "blob", b"unreferenced\0\xff");
    tag(&orphan, "blob", "dangling");
    success(s.git().args(["update-ref", "HEAD", &merge]));
    success(s.git().args(["update-ref", "refs/tags/outer", &outer]));
    success(s.git().args(["read-tree", "--reset", "-u", "HEAD"]));
}

#[test]
fn convert_native_objects_both_ways_matches_git() {
    for (from, to) in [("sha1", "sha256"), ("sha256", "sha1")] {
        let source = Sandbox::new();
        let oracle = Sandbox::new();
        for (s, format) in [(&source, from), (&oracle, to)] {
            success(
                s.cogit()
                    .args(["init", &format!("--object-format={format}")]),
            );
        }
        let literal = write(&source, "blob", b"unreferenced\0\xff");
        fixture(&source, &literal);
        fixture(&oracle, &literal);
        let dest = source.work.with_file_name("converted");
        success(
            source
                .cogit()
                .args(["convert", &format!("--object-format={to}")])
                .arg(&dest),
        );
        for args in [
            &["show-ref", "--head", "--dereference"][..],
            &["cat-file", "--batch-all-objects", "--batch-check"],
        ] {
            let actual = success(
                source
                    .git_raw()
                    .arg("--git-dir")
                    .arg(dest.join(".cogit"))
                    .args(args),
            );
            assert_eq!(
                actual,
                success(oracle.git().args(args)),
                "{from} to {to}: {args:?}"
            );
        }
    }
}

#[test]
fn refuses_unreferenced_signed_tags_without_publishing() {
    for armor in [
        "PGP SIGNATURE",
        "SSH SIGNATURE",
        "SIGNED MESSAGE",
        "PGP MESSAGE",
    ] {
        let s = Sandbox::new();
        success(s.cogit().arg("init"));
        let blob = write(&s, "blob", b"data");
        let body = format!("object {blob}\ntype blob\ntag signed\ntagger {WHO}\n\ntext\n-----BEGIN {armor}-----\nopaque\n-----END {armor}-----\n");
        write(&s, "tag", body.as_bytes());
        let dest = s.work.with_file_name("converted");
        failure(
            s.cogit()
                .args(["convert", "--object-format=sha256"])
                .arg(&dest),
        );
        assert!(!dest.exists());
    }
}
