mod common;

use common::{failure, success, success_with_input, Sandbox};
use std::fs;

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap().trim_end().to_owned()
}

fn git(s: &Sandbox, args: &[&str]) -> String {
    text(success(s.git().args(args)))
}

fn cogit(s: &Sandbox, args: &[&str]) -> String {
    text(success(s.cogit().args(args)))
}

// No index or worktree changes: alternate writers on the same empty-tree history.
fn history(hash: &str, refs: &str) -> (Sandbox, String, String) {
    let s = Sandbox::new();
    cogit(&s, &["init", "--object-format", hash, "--ref-format", refs]);
    let tree = text(success_with_input(s.git().arg("mktree"), b""));
    let one = git(&s, &["commit-tree", &tree, "-m", "one"]);
    let two = git(&s, &["commit-tree", &tree, "-p", &one, "-m", "two"]);
    success(
        s.git()
            .args(["update-ref", "-m", "first", "HEAD", &one])
            .env("GIT_COMMITTER_DATE", "@1100000000 +0000"),
    );
    success(
        s.cogit()
            .args(["update-ref", "HEAD", &two, &one])
            .env("GIT_COMMITTER_DATE", "@1100000001 +0000"),
    );
    (s, one, two)
}

#[test]
fn sha256_packed_peels_reflog_selectors_and_expiry_match_git() {
    let (s, one, two) = history("sha256", "files");
    let dir = s.work.join(".cogit");
    assert_eq!(two.len(), 64);
    let zero = "0".repeat(64);
    cogit(&s, &["update-ref", "refs/heads/topic", &one, &zero]);
    assert!(fs::read_to_string(dir.join("logs/refs/heads/topic"))
        .unwrap()
        .starts_with(&format!("{zero} {one} ")));
    git(&s, &["tag", "-a", "release", "-m", "release"]);
    let refs = git(&s, &["show-ref", "-d"]);
    cogit(&s, &["pack-refs", "--all"]);
    assert_eq!(git(&s, &["show-ref", "-d"]), refs);
    assert!(fs::read_to_string(dir.join("packed-refs"))
        .unwrap()
        .contains(&format!("refs/tags/release\n^{two}\n")));
    assert_eq!(cogit(&s, &["rev", "release^{}"]), two);
    assert_eq!(
        cogit(&s, &["reflog"]),
        git(&s, &["reflog", "--format=%H %gD: %gs", "HEAD"])
    );
    let path = dir.join("logs/refs/heads/main");
    let original = fs::read(&path).unwrap();
    // The old zero ID denotes an unborn branch, not an unreachable commit.
    let preview = cogit(
        &s,
        &[
            "reflog",
            "expire",
            "main",
            "--expire-unreachable=1100000002",
        ],
    );
    assert!(preview.contains("0 of 2 entries"));
    assert_eq!(fs::read(&path).unwrap(), original);
    git(
        &s,
        &[
            "reflog",
            "expire",
            "--expire=@1100000001",
            "--expire-unreachable=never",
            "refs/heads/main",
        ],
    );
    let expected = fs::read(&path).unwrap();
    fs::write(&path, original).unwrap();
    let report = cogit(
        &s,
        &["reflog", "expire", "main", "--expire=1100000001", "--apply"],
    );
    assert!(report.contains(&format!("{zero} {one} 1100000000 age")));
    assert_eq!(fs::read(path).unwrap(), expected);
    assert_eq!(cogit(&s, &["rev", "main@{1}"]), one);
    assert_eq!(git(&s, &["rev-parse", "main@{1}"]), one);
}

#[test]
fn mixed_ids_in_loose_packed_peeled_or_log_fields_stop_publication() {
    for (hash, other_width) in [("sha1", 64), ("sha256", 40)] {
        let (s, one, two) = history(hash, "files");
        let dir = s.work.join(".cogit");
        let wrong = "1".repeat(other_width);
        failure(s.cogit().args([
            "update-ref",
            "refs/heads/topic",
            &two,
            &"0".repeat(other_width),
        ]));
        assert!(!dir.join("refs/heads/topic").exists());
        let log = dir.join("logs/HEAD");
        let original = fs::read_to_string(&log).unwrap();
        for bad in [
            original.replacen(&"0".repeat(one.len()), &"0".repeat(other_width), 1),
            original.replacen(&one, &wrong, 1),
        ] {
            fs::write(&log, &bad).unwrap();
            failure(s.cogit().arg("reflog"));
            failure(s.cogit().args(["rev", "HEAD@{0}"]));
            failure(
                s.cogit()
                    .args(["reflog", "expire", "HEAD", "--expire=1100000002", "--apply"]),
            );
            failure(s.cogit().args(["update-ref", "HEAD", &one, &two]));
            assert_eq!(fs::read_to_string(&log).unwrap(), bad);
            assert_eq!(git(&s, &["rev-parse", "HEAD"]), two);
        }
        fs::write(log, original).unwrap();
        git(&s, &["pack-refs", "--all"]);
        let main = dir.join("refs/heads/main");
        fs::write(&main, format!("{wrong}\n")).unwrap();
        failure(s.cogit().args(["rev", "HEAD"]));
        failure(s.cogit().arg("pack-refs"));
        assert_eq!(fs::read_to_string(&main).unwrap(), format!("{wrong}\n"));
        fs::remove_file(main).unwrap();
        let packed = dir.join("packed-refs");
        for bad in [
            format!("{wrong} refs/heads/main\n"),
            format!("{two} refs/heads/main\n^{wrong}\n"),
        ] {
            fs::write(&packed, &bad).unwrap();
            failure(s.cogit().arg("show-ref"));
            failure(s.cogit().arg("pack-refs"));
            assert_eq!(fs::read_to_string(&packed).unwrap(), bad);
        }
    }
}

#[test]
fn sha256_indexed_reftables_and_log_only_tombstones_round_trip() {
    let (s, one, two) = history("sha256", "reftable");
    git(&s, &["tag", "-a", "release", "-m", "release"]);
    let batch: String = (0..1100)
        .map(|i| format!("create refs/heads/topic-{i:04} {two}\n"))
        .collect();
    success_with_input(
        s.git().args(["update-ref", "--stdin", "-m", "batch"]),
        batch.as_bytes(),
    );
    git(&s, &["pack-refs", "--all"]);
    assert_eq!(cogit(&s, &["show-ref"]), git(&s, &["show-ref"]));
    assert_eq!(cogit(&s, &["rev", "release^{}"]), two);
    assert_eq!(cogit(&s, &["rev", "HEAD@{1}"]), one);
    assert!(cogit(&s, &["reflog", "topic-1099"]).contains("batch"));
    let refs = git(&s, &["show-ref", "-d"]);
    cogit(&s, &["reflog", "delete", "HEAD@{1}"]);
    assert_eq!(git(&s, &["reflog", "--format=%H", "HEAD"]), two);
    cogit(&s, &["pack-refs"]);
    assert_eq!(git(&s, &["show-ref", "-d"]), refs);
    assert_eq!(git(&s, &["reflog", "--format=%H", "HEAD"]), two);
    assert_eq!(git(&s, &["rev-parse", "main@{1}"]), one);
    git(&s, &["refs", "verify"]);
}

#[test]
fn symbolic_only_tables_must_still_match_repository_hash_and_version() {
    let init = |hash| {
        let s = Sandbox::new();
        cogit(
            &s,
            &["init", "--object-format", hash, "--ref-format=reftable"],
        );
        let dir = s.work.join(".cogit/reftable");
        let name = fs::read_to_string(dir.join("tables.list")).unwrap();
        let table = dir.join(name.trim_end());
        let bytes = fs::read(&table).unwrap();
        (s, table, bytes)
    };
    let (legacy, v1, sha1) = init("sha1");
    let (modern, v2, sha256) = init("sha256");
    assert_eq!(&sha256[..5], b"REFT\x02");
    assert_eq!(&sha256[24..28], b"s256");
    // Change both copies and recompute the footer CRC to isolate the hash check.
    let mut bad = sha256.clone();
    let footer = bad.len() - 72;
    for offset in [0, footer] {
        bad[offset + 24..offset + 28].copy_from_slice(b"sha1");
    }
    let mut crc = flate2::Crc::new();
    crc.update(&bad[footer..footer + 68]);
    bad[footer + 68..].copy_from_slice(&crc.sum().to_be_bytes());
    for (s, table, bytes) in [
        (&legacy, &v1, sha256),
        (&modern, &v2, sha1),
        (&modern, &v2, bad),
    ] {
        fs::write(table, &bytes).unwrap();
        failure(s.cogit().args(["symbolic-ref", "HEAD"]));
        failure(s.cogit().arg("pack-refs"));
        assert_eq!(fs::read(table).unwrap(), bytes);
        assert!(!table.with_file_name("tables.list.lock").exists());
    }
}
