mod common;
use common::{failure, success, success_with_input, Sandbox};
use sha1::{Digest, Sha1};
use std::fs;

fn init() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    s
}
fn index(s: &Sandbox) -> Vec<u8> {
    fs::read(s.work.join(".cogit/index")).unwrap()
}
fn version(s: &Sandbox, expected: u8) {
    let args = ["update-index", "--show-index-version"];
    assert_eq!(
        success(s.cogit().args(args)),
        format!("{expected}\n").as_bytes()
    );
    if expected != 0 {
        assert_eq!(index(s)[7], expected);
    }
}
fn entries(s: &Sandbox) -> Vec<u8> {
    let args = ["ls-files", "--stage", "-z"];
    let git = success(s.git().args(args));
    assert_eq!(success(s.cogit().args(args)), git);
    git
}
fn convert(s: &Sandbox, n: u8) {
    success(
        s.cogit()
            .args(["update-index", "--index-version", &n.to_string()]),
    );
}
fn blob(s: &Sandbox) -> String {
    String::from_utf8(success_with_input(
        s.git().args(["hash-object", "-w", "--stdin"]),
        b"body",
    ))
    .unwrap()
    .trim()
    .to_owned()
}

#[test]
fn native_prefix_encoding_matches_exact_bytes_across_varint_boundaries() {
    let s = init();
    version(&s, 0);
    let oid = blob(&s);
    let mut input = Vec::new();
    // No worktree materialization: even a path longer than PATH_MAX is legal
    // in the index. Include non-UTF-8 and a path crossing the 12-bit limit.
    for (i, n) in [1, 127, 128, 255, 4095, 4100, 16511, 16512]
        .into_iter()
        .enumerate()
    {
        input.extend(format!("100644 {oid}\t").as_bytes());
        input.push(b'a' + i as u8);
        input.extend(std::iter::repeat_n(b'x', n - 1));
        input.push(0);
    }
    for path in [b"z/\xffa", b"z/\xffb"] {
        input.extend(format!("100644 {oid}\t").as_bytes());
        input.extend(path);
        input.push(0);
    }
    success_with_input(s.git().args(["update-index", "-z", "--index-info"]), &input);
    let before = entries(&s);
    let oracle = s.work.join("oracle");
    fs::write(&oracle, index(&s)).unwrap();
    success(
        s.git()
            .env("GIT_INDEX_FILE", &oracle)
            .args(["update-index", "--index-version=4"]),
    );
    convert(&s, 4);
    version(&s, 4);
    assert_eq!(index(&s), fs::read(oracle).unwrap());
    assert_eq!(entries(&s), before);
    convert(&s, 3);
    version(&s, 2);
    assert_eq!(entries(&s), before);
}

#[test]
fn version_survives_track_save_tree_sparse_split_gc_and_undo() {
    let s = init();
    convert(&s, 4);
    version(&s, 4);
    assert!(entries(&s).is_empty());
    for dir in ["keep", "hide"] {
        fs::create_dir(s.work.join(dir)).unwrap();
        for leaf in ["common-a", "common-b"] {
            fs::write(s.work.join(dir).join(leaf), leaf).unwrap();
        }
    }
    let c = |args: &[&str]| success(s.cogit().args(args));
    c(&["track", "."]);
    version(&s, 4);
    let intent = entries(&s);
    convert(&s, 2);
    version(&s, 3);
    assert_eq!(entries(&s), intent);
    convert(&s, 4);
    c(&["save", "base"]);
    c(&["update-index", "--refresh"]);
    let tree = c(&["write-tree"]);
    assert!(index(&s).windows(4).any(|x| x == b"TREE"));
    assert_eq!(tree, success(s.git().arg("write-tree")));
    c(&["gc", "--apply"]);
    version(&s, 4);
    c(&["update-index", "--split-index"]);
    let base = success(s.git().args(["rev-parse", "--shared-index-path"]));
    let base = s.work.join(std::str::from_utf8(&base).unwrap().trim());
    let original = fs::read(&base).unwrap();
    assert_eq!(original[7], 4);
    c(&["sparse-checkout", "set", "keep"]);
    let tags = ["ls-files", "-t", "-z"];
    assert_eq!(c(&tags), success(s.git().args(tags)));
    assert!(c(&["ls-files", "-u"]).is_empty());
    assert!(!s.work.join("hide/common-a").exists());
    fs::write(s.work.join("keep/common-a"), b"modified").unwrap();
    c(&["save", "edit", "keep/common-a"]);
    version(&s, 4);
    let edited = entries(&s);
    c(&["gc", "--apply"]);
    c(&["undo"]);
    assert_ne!(entries(&s), edited);
    c(&["redo"]);
    assert_eq!(entries(&s), edited);
    c(&["sparse-checkout", "disable"]);
    assert_eq!(fs::read(s.work.join("hide/common-a")).unwrap(), b"common-a");
    assert_eq!(fs::read(&base).unwrap(), original);
    c(&["update-index", "--no-split-index"]);
    version(&s, 4);
    assert_eq!(entries(&s), edited);
    assert_eq!(
        c(&["write-tree"]),
        success(s.git().args(["rev-parse", "HEAD^{tree}"]))
    );
    success(s.git().args(["fsck", "--strict"]));
}

#[test]
fn read_native_split_then_convert_the_overlay_without_replacing_its_base() {
    let s = init();
    for i in 0..32 {
        fs::write(s.work.join(format!("file{i:02}")), i.to_string()).unwrap();
    }
    success(s.git().args(["add", "--", "file*"]));
    success(s.git().args(["update-index", "--index-version=4"]));
    success(s.git().args(["update-index", "--split-index"]));
    version(&s, 4);
    let base = success(s.git().args(["rev-parse", "--shared-index-path"]));
    fs::write(s.work.join("file10"), b"ten").unwrap();
    fs::write(s.work.join("file-new"), b"new").unwrap();
    success(s.cogit().args(["add", "file10", "file-new"]));
    let expected = entries(&s);
    for n in [2, 4] {
        convert(&s, n);
        version(&s, n);
        assert_eq!(entries(&s), expected);
        assert_eq!(
            success(s.git().args(["rev-parse", "--shared-index-path"])),
            base
        );
    }
}

#[test]
fn repeated_conflict_names_keep_their_stages_and_an_empty_suffix() {
    let s = init();
    let id = blob(&s);
    let rows = (1..=3)
        .map(|stage| format!("100644 {id} {stage}\tsame\n"))
        .collect::<String>();
    success_with_input(
        s.git().args(["update-index", "--index-info"]),
        rows.as_bytes(),
    );
    success(s.git().args(["update-index", "--index-version=4"]));
    let native = index(&s);
    let before = entries(&s);
    assert_eq!(&native[12 + 68 + 62..12 + 68 + 64], &[0, 0]);
    convert(&s, 2);
    convert(&s, 4);
    assert_eq!(index(&s), native);
    assert_eq!(entries(&s), before);
    failure(s.cogit().arg("write-tree"));
}

#[test]
fn inspect_stat_flags_and_conflicts_without_refreshing_the_index() {
    let s = init();
    let id = blob(&s);
    for path in ["tracked", "skip", "new", "tab\tname"] {
        fs::write(s.work.join(path), b"payload").unwrap();
    }
    success(s.git().args(["add", "tracked", "skip", "tab\tname"]));
    success(s.git().args(["update-index", "--skip-worktree", "skip"]));
    success(s.git().args(["add", "-N", "new"]));
    let rows = (1..=3)
        .map(|stage| format!("100644 {id} {stage}\tunmerged\n"))
        .collect::<String>();
    success_with_input(
        s.git().args(["update-index", "--index-info"]),
        rows.as_bytes(),
    );
    for n in [3, 4] {
        convert(&s, n);
        let before = index(&s);
        for flags in [
            &["-t"][..],
            &["--unmerged"],
            &["-tuz"],
            &["--debug"],
            &["-tsz", "--debug"],
            &["-u", "--debug"],
        ] {
            let expected = success(s.git().arg("ls-files").args(flags));
            assert_eq!(
                success(s.cogit().arg("ls-files").args(flags)),
                expected,
                "{flags:?}"
            );
        }
        assert_eq!(index(&s), before);
    }
}

#[test]
fn malformed_names_unknown_extensions_and_locks_never_get_rewritten() {
    let s = init();
    fs::write(s.work.join("ab"), b"test").unwrap();
    success(s.cogit().args(["add", "ab"]));
    convert(&s, 4);
    let path = s.work.join(".cogit/index");
    let good = index(&s);
    let lock = s.work.join(".cogit/index.lock");
    fs::write(&lock, b"busy").unwrap();
    failure(s.cogit().args(["update-index", "--index-version=2"]));
    assert_eq!(index(&s), good);
    assert_eq!(fs::read(&lock).unwrap(), b"busy");
    fs::remove_file(&lock).unwrap();
    let body = &good[..good.len() - 20];
    let start = 12 + 62;
    for tail in [
        b"\x01ab\0".as_slice(),
        b"\x80",
        &[0xff; 16],
        b"\0ab",
        b"\0a\0",
        b"\0..\0",
        b"\0ab\0\0",
        b"\0ab\0REUC\0\0\0\0",
    ] {
        let mut data = [&body[..start], tail].concat();
        data.extend(Sha1::digest(&data));
        fs::write(&path, &data).unwrap();
        if !tail.windows(4).any(|x| x == b"REUC") {
            failure(s.cogit().arg("ls-files"));
        }
        failure(s.cogit().args(["update-index", "--index-version=2"]));
        failure(s.cogit().args(["gc", "--apply"]));
        assert_eq!(index(&s), data);
        assert!(!lock.exists());
    }
}
