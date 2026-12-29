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
        assert_eq!(tables(&s), before);
        assert_eq!(fs::read(&path).unwrap(), b"foreign");
        fs::remove_file(path).unwrap();
        assert_eq!(g(&s, &["cat-file", "-p", &garbage]), "preserve");
    }
}
