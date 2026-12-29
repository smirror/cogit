mod common;
use common::{failure, success, success_with_input, Sandbox};
use std::{collections::BTreeMap, fs};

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
fn tables(s: &Sandbox) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(s.work.join(".cogit/reftable"))
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().into_string().unwrap(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}
fn fixture(hash: &str) -> Sandbox {
    let s = Sandbox::new();
    c(
        &s,
        &["init", "--object-format", hash, "--ref-format=reftable"],
    );
    fs::write(s.work.join("a"), b"base").unwrap();
    c(&s, &["track", "a"]);
    c(&s, &["save", "base"]);
    s
}
fn blob(s: &Sandbox, data: &[u8]) -> String {
    String::from_utf8(success_with_input(
        s.git().args(["hash-object", "-w", "--stdin"]),
        data,
    ))
    .unwrap()
    .trim_end()
    .into()
}

#[test]
fn collection_keeps_log_only_objects_and_local_shelves_without_changing_the_stack() {
    for hash in ["sha1", "sha256"] {
        let s = fixture(hash);
        let old = blob(&s, b"only reachable via log");
        let new = blob(&s, b"current");
        let garbage = blob(&s, b"discard");
        let zero = "0".repeat(old.len());
        let name = "refs/lab/asset";
        c(&s, &["update-ref", name, &old, &zero]);
        c(&s, &["update-ref", name, &new, &old]);
        assert!(c(&s, &["reflog", name]).contains(&old));
        fs::write(s.work.join("a"), b"shelf").unwrap();
        c(&s, &["shelve"]);
        c(&s, &["pack"]);
        c(&s, &["multi-pack-index", "write"]);
        let before = tables(&s);
        let preview = c(&s, &["gc"]);
        assert!(preview.contains(&garbage) && !preview.contains(&old));
        assert_eq!(tables(&s), before);
        c(&s, &["gc", "--apply"]);
        assert_eq!(tables(&s), before);
        assert_eq!(g(&s, &["cat-file", "-p", &old]), "only reachable via log");
        assert_eq!(g(&s, &["rev-parse", name]), new);
        failure(s.git().args(["cat-file", "-p", &garbage]));
        g(&s, &["multi-pack-index", "verify"]);
        g(&s, &["refs", "verify"]);
        c(&s, &["unshelve"]);
        assert_eq!(fs::read(s.work.join("a")).unwrap(), b"shelf");
        c(&s, &["undo"]);
        assert_eq!(fs::read(s.work.join("a")).unwrap(), b"base");
        c(&s, &["redo"]);
        g(&s, &["fsck", "--strict"]);
    }
}

fn movements(hash: &str) -> Sandbox {
    let s = fixture(hash);
    let first = g(&s, &["rev-parse", "HEAD"]);
    let second = g(
        &s,
        &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "other"],
    );
    for (date, tip) in [
        (1100000000, &second),
        (1100000001, &first),
        (1100000002, &second),
        (1100000003, &first),
    ] {
        success(
            s.git()
                .args(["update-ref", "-m", "move", "HEAD", tip])
                .env("GIT_COMMITTER_DATE", format!("@{date} +0000")),
        );
    }
    s
}

#[test]
fn reftable_expiry_matches_native_cutoffs_and_survives_compaction() {
    for hash in ["sha1", "sha256"] {
        let s = movements(hash);
        let native = movements(hash);
        for (name, age, unreachable) in [
            ("refs/heads/main", 1100000001, 0),
            ("HEAD", 0, 1100000002),
            ("HEAD", 1200000000, 0),
        ] {
            let before = tables(&s);
            let tips = g(&s, &["show-ref"]);
            let age_arg = format!("--expire={age}");
            let lost_arg = format!("--expire-unreachable={unreachable}");
            let mut args = vec!["reflog", "expire", name, &age_arg, &lost_arg];
            let preview = c(&s, &args);
            assert!(
                preview.contains("dry-run:") && preview.contains("expire "),
                "{preview}"
            );
            assert_eq!(tables(&s), before);
            args.push("--apply");
            assert_eq!(c(&s, &args), preview.replace("dry-run:", "apply:"));
            assert_eq!(g(&s, &["show-ref"]), tips);
            let git_cutoff = |n| {
                if n == 0 {
                    "never".to_owned()
                } else {
                    format!("@{n}")
                }
            };
            g(
                &native,
                &[
                    "reflog",
                    "expire",
                    &format!("--expire={}", git_cutoff(age)),
                    &format!("--expire-unreachable={}", git_cutoff(unreachable)),
                    name,
                ],
            );
            for log in ["HEAD", "refs/heads/main"] {
                let show = ["reflog", "show", "--format=%H %gs", log];
                assert_eq!(g(&s, &show), g(&native, &show));
            }
            if age == 1200000000 {
                assert!(c(&s, &["reflog", "HEAD"]).is_empty());
                g(&s, &["reflog", "exists", "HEAD"]);
                g(&native, &["reflog", "exists", "HEAD"]);
            }
            let unchanged = tables(&s);
            assert!(c(&s, &args).contains("apply: 0 of"));
            assert_eq!(tables(&s), unchanged);
            c(&s, &["pack-refs", "--all"]);
            g(&s, &["refs", "verify"]);
            let show = ["reflog", "show", "--format=%H %gs", name];
            assert_eq!(g(&s, &show), g(&native, &show));
        }
        c(&s, &["gc", "--apply"]);
        g(&s, &["fsck", "--strict"]);
    }
}

#[test]
fn foreign_lock_or_unlisted_table_or_files_overlay_prevents_collection() {
    let s = fixture("sha256");
    let garbage = blob(&s, b"preserve");
    for file in [
        "reftable/tables.list.lock",
        "reftable/0x000000000003-0x000000000003-12345678.ref",
        "packed-refs",
        "refs/foreign",
    ] {
        let path = s.work.join(".cogit").join(file);
        fs::write(&path, b"foreign").unwrap();
        let before = tables(&s);
        failure(s.cogit().args(["gc", "--apply"]));
        failure(
            s.cogit()
                .args(["reflog", "expire", "HEAD", "--expire=1200000000", "--apply"]),
        );
        assert_eq!(tables(&s), before);
        assert_eq!(fs::read(&path).unwrap(), b"foreign");
        fs::remove_file(path).unwrap();
        assert_eq!(g(&s, &["cat-file", "-p", &garbage]), "preserve");
    }
}
