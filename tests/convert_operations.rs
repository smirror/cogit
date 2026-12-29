mod common;

use common::{failure, success, Sandbox};
use std::fs;

fn git(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args)))
        .unwrap()
        .trim_end()
        .into()
}

fn records(s: &Sandbox) -> usize {
    fs::read_dir(s.work.join(".cogit"))
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .as_encoded_bytes()
                .starts_with(b"operation-")
        })
        .count()
}

fn convert(s: &mut Sandbox, format: &str) {
    let target = s.work.with_file_name("converted");
    let cursor = s.work.join(".cogit/operations");
    let before = fs::read(&cursor).unwrap();
    let count = records(s);
    let refs = git(s, &["rev-parse", "--show-ref-format"]);
    success(
        s.cogit()
            .arg("convert")
            .arg(format!("--object-format={format}"))
            .arg(&target),
    );
    assert_eq!(fs::read(cursor).unwrap(), before);
    s.work = target;
    assert_eq!(git(s, &["rev-parse", "--show-ref-format"]), refs);
    assert_eq!(git(s, &["rev-parse", "--show-object-format"]), format);
    assert_eq!(records(s), count);
    // Verify every journal and both sides of the cursor, not just the next undo.
    success(s.cogit().arg("gc"));
}

#[test]
fn converts_ref_history_and_records_discarded_from_redo() {
    let mut s = Sandbox::new();
    success(s.cogit().args(["init", "--object-format=sha1"]));
    fs::write(s.work.join("a"), "base").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "original"]));
    success(s.cogit().args(["branch", "discarded"]));
    success(s.cogit().arg("undo"));
    success(s.cogit().args(["amend", "replacement"]));
    success(s.cogit().args(["switch", "topic"]));
    success(s.cogit().arg("undo"));

    convert(&mut s, "sha256");
    let replacement = git(&s, &["rev-parse", "HEAD"]);
    success(s.cogit().arg("redo"));
    assert_eq!(git(&s, &["symbolic-ref", "HEAD"]), "refs/heads/topic");
    success(s.cogit().arg("undo"));
    assert_eq!(git(&s, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    success(s.cogit().arg("undo"));
    let original = git(&s, &["rev-parse", "HEAD"]);
    assert_ne!(original, replacement);
    assert_eq!(
        git(&s, &["rev-parse", &format!("refs/cogit/backup/{original}")]),
        original
    );
    success(s.cogit().arg("redo"));
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), replacement);
}

#[test]
fn converts_occupied_shelf_and_its_pending_unshelve() {
    let mut s = Sandbox::new();
    success(
        s.cogit()
            .args(["init", "--object-format=sha256", "--ref-format=reftable"]),
    );
    let a = s.work.join("a");
    fs::write(&a, "base").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "base"]));
    fs::write(&a, "picked").unwrap();
    success(s.cogit().args(["pick", "a"]));
    fs::write(&a, b"working\0\xff").unwrap();
    success(s.cogit().arg("shelve"));
    success(s.cogit().arg("unshelve"));
    success(s.cogit().arg("undo"));

    convert(&mut s, "sha1");
    let a = s.work.join("a");
    assert_eq!(fs::read(&a).unwrap(), b"base");
    success(s.cogit().arg("redo"));
    assert_eq!(fs::read(&a).unwrap(), b"working\0\xff");
    assert_eq!(git(&s, &["show", ":a"]), "picked");
    failure(s.cogit().arg("unshelve"));
    success(s.cogit().arg("undo"));
    assert_eq!(git(&s, &["show", ":a"]), "base");
    success(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(&a).unwrap(), b"working\0\xff");
    assert_eq!(git(&s, &["show", ":a"]), "picked");
}
