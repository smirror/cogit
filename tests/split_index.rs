mod common;
use cogit::index::{self, Snapshot};
use common::{failure, success, Sandbox};
use sha1::{Digest, Sha1};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

fn fixture(count: usize) -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let mut add = s.git();
    add.args(["add", "--"]);
    for i in 0..count {
        let name = format!("f{i:03}");
        fs::write(s.work.join(&name), &name).unwrap();
        add.arg(name);
    }
    if count != 0 {
        success(&mut add);
    }
    s
}

fn shared(s: &Sandbox) -> PathBuf {
    let path = success(s.git().args(["rev-parse", "--shared-index-path"]));
    let path = std::str::from_utf8(&path).unwrap().trim();
    assert!(path.contains("sharedindex."));
    s.work.join(path)
}

fn check(s: &Sandbox) -> Vec<u8> {
    let args = ["ls-files", "--stage", "-z"];
    let expected = success(s.git().args(args));
    assert_eq!(success(s.cogit().args(args)), expected);
    expected
}

#[test]
fn cogit_writes_runs_literals_and_sorted_additions_against_the_original_base() {
    let s = fixture(260);
    let index = s.work.join(".cogit/index");
    let oracle = index.with_file_name("expected");
    fs::copy(&index, &oracle).unwrap();
    let expected = check(&s);
    success(s.cogit().args(["update-index", "--split-index"]));
    let base = shared(&s);
    let original = fs::read(&base).unwrap();
    assert_eq!(check(&s), expected);
    assert_eq!(&fs::read(&index).unwrap()[8..12], &[0; 4]);

    // A literal, a full run, a gap and another literal. Deletions before
    // replacements must not shift their bit positions.
    for i in (64..128).chain([1, 255]) {
        fs::remove_file(s.work.join(format!("f{i:03}"))).unwrap();
    }
    for i in (128..192).chain([63, 257]) {
        fs::write(s.work.join(format!("f{i:03}")), "edited").unwrap();
    }
    for path in ["a", "f123x", "z"] {
        fs::write(s.work.join(path), "addition").unwrap();
    }
    success(
        s.git()
            .env("GIT_INDEX_FILE", &oracle)
            .args(["add", "-A", "--", "a", "f*", "z"]),
    );
    let expected = success(
        s.git()
            .env("GIT_INDEX_FILE", &oracle)
            .args(["ls-files", "--stage", "-z"]),
    );
    success(s.cogit().args(["add", "-A"]));
    assert_eq!(shared(&s), base);
    assert_eq!(fs::read(&base).unwrap(), original);
    assert!(fs::metadata(&index).unwrap().len() < original.len() as u64);
    assert_eq!(check(&s), expected);
    success(s.git().args(["update-index", "--no-split-index"]));
    assert_eq!(check(&s), expected);
}

#[test]
fn git_split_with_unnamed_replacements_and_intent_survives_cogit_updates() {
    let s = fixture(140);
    fs::write(s.work.join("pending"), "not staged").unwrap();
    success(s.git().args(["add", "-N", "pending"]));
    success(s.git().args(["update-index", "--split-index"]));
    let base = shared(&s);
    check(&s);
    success(s.git().args(["update-index", "--skip-worktree", "f001"]));
    success(
        s.git()
            .args(["update-index", "--force-remove", "f000", "f065"]),
    );
    for name in ["a", "f064", "f139", "z"] {
        fs::write(s.work.join(name), "new").unwrap();
    }
    success(s.git().args(["add", "a", "f064", "f139", "z"]));
    let before = check(&s);
    let debug = || {
        success(
            s.git()
                .args(["ls-files", "-t", "--debug", "f001", "pending"]),
        )
    };
    let flags = debug();
    assert!(flags.starts_with(b"S f001\n"));
    fs::write(s.work.join("f010"), "cogit edit").unwrap();
    success(s.cogit().args(["add", "f010"]));
    assert_eq!(shared(&s), base);
    let after = check(&s);
    assert_ne!(before, after);
    assert_eq!(debug(), flags);
    let tree = success(s.git().arg("write-tree"));
    success(s.cogit().args(["update-index", "--no-split-index"]));
    assert!(success(s.git().args(["rev-parse", "--shared-index-path"])).is_empty());
    assert_eq!(check(&s), after);
    assert_eq!(
        success(s.git().args(["ls-files", "-t", "f001"])),
        b"S f001\n"
    );
    assert_eq!(success(s.git().arg("write-tree")), tree);
}

// Keep outer checksums valid so failures reach the link decoder.
fn with_link(index: &[u8], link: &[u8]) -> Vec<u8> {
    let mut bytes = index[..index.len() - 20].to_vec();
    bytes.extend(b"link");
    bytes.extend((link.len() as u32).to_be_bytes());
    bytes.extend(link);
    bytes.extend(Sha1::digest(&bytes));
    bytes
}

#[test]
fn empty_native_base_and_zero_id_without_a_shared_file() {
    let s = fixture(0);
    success(s.git().args(["update-index", "--split-index"]));
    assert!(check(&s).is_empty());
    let s = fixture(1);
    let path = s.work.join(".cogit/index");
    let full = fs::read(&path).unwrap();
    let expected = check(&s);
    fs::write(&path, with_link(&full, &[0; 20])).unwrap();
    assert_eq!(check(&s), expected);
    fs::write(s.work.join("f000"), "changed").unwrap();
    success(s.cogit().args(["add", "f000"]));
    assert_ne!(check(&s), expected);
}

fn refused(s: &Sandbox) {
    let path = s.work.join(".cogit/index");
    let before = fs::read(&path).unwrap();
    failure(s.cogit().arg("ls-files"));
    failure(s.cogit().args(["update-index", "--no-split-index"]));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!path.with_extension("lock").exists());
}

#[test]
fn bad_shared_files_do_not_fall_back_to_the_delta_or_get_overwritten() {
    let s = fixture(1);
    let path = s.work.join(".cogit/index");
    let full = fs::read(&path).unwrap();
    let stamp = path.metadata().unwrap().modified().unwrap();
    success(s.cogit().args(["update-index", "--split-index"]));
    let base = shared(&s);
    let backup = base.with_extension("backup");
    fs::rename(&base, &backup).unwrap();
    refused(&s);
    symlink(&backup, &base).unwrap();
    refused(&s);
    fs::remove_file(&base).unwrap();
    let mut corrupt = fs::read(&backup).unwrap();
    corrupt[12] ^= 1;
    fs::write(&base, corrupt).unwrap();
    refused(&s);
    let wrong = index::encode(&Snapshot::new()).unwrap();
    fs::write(&base, &wrong).unwrap(); // valid checksum, wrong filename
    refused(&s);
    fs::write(&path, &full).unwrap();
    // Restore the original racy-stat window too. A new index timestamp can
    // change which cached stats must be cleared, producing a different base.
    fs::File::open(&path).unwrap().set_modified(stamp).unwrap();
    failure(s.cogit().args(["update-index", "--split-index"]));
    assert_eq!(fs::read(&base).unwrap(), wrong);
    assert_eq!(fs::read(&path).unwrap(), full);
    fs::rename(backup, &base).unwrap();
    success(s.cogit().args(["update-index", "--split-index"]));
    check(&s);
}

#[test]
fn reject_nested_bases_and_out_of_order_additions_even_with_valid_checksums() {
    let s = fixture(2);
    let path = s.work.join(".cogit/index");
    let mut full = fs::read(&path).unwrap();
    let nested = with_link(&full, &[0; 20]);
    let id = &nested[nested.len() - 20..];
    let base = path.with_file_name(format!("sharedindex.{}", hex::encode(id)));
    fs::write(base, &nested).unwrap();
    let empty = index::encode(&Snapshot::new()).unwrap();
    let zero = bitmap(0, &[0], 0);
    fs::write(&path, with_link(&empty, &[id, &zero, &zero].concat())).unwrap();
    refused(&s);

    // Two equal-sized v2 records, deliberately reversed in the addition stream.
    full[12..12 + 2 * 72].rotate_left(72);
    fs::write(&path, with_link(&full, &[0; 20])).unwrap();
    refused(&s);
}

fn bitmap(bits: u32, words: &[u64], last: u32) -> Vec<u8> {
    let mut out = bits.to_be_bytes().to_vec();
    out.extend((words.len() as u32).to_be_bytes());
    for word in words {
        out.extend(word.to_be_bytes());
    }
    out.extend(last.to_be_bytes());
    out
}

#[test]
fn reject_bad_ewah_sizes_markers_and_inconsistent_replacements() {
    let s = fixture(1);
    let path = s.work.join(".cogit/index");
    success(s.cogit().args(["update-index", "--split-index"]));
    let full = fs::read(shared(&s)).unwrap();
    let id = &full[full.len() - 20..];
    let empty = index::encode(&Snapshot::new()).unwrap();
    let zero = bitmap(0, &[0], 0);
    let one = bitmap(1, &[1 << 33, 1], 0);
    for bad in [
        vec![],
        bitmap(0, &[], 0),
        bitmap(u32::MAX, &[0], 0),
        bitmap(1, &[u64::MAX], 0),
        bitmap(1, &[1 << 33], 0),
        bitmap(1, &[1 << 33, 2], 0),
        bitmap(1, &[1 << 33, 1], 1),
        bitmap(2, &[1 << 33, 2], 0),
        [zero.as_slice(), &[1]].concat(),
        one.clone(), // missing replacement
    ] {
        fs::write(&path, with_link(&empty, &[id, &zero, &bad].concat())).unwrap();
        refused(&s);
    }
    let mut unnamed = full.clone();
    unnamed[72..84].fill(0); // flags and name of the only v2 entry
    unnamed.drain(76..84); // now padded to 64, not 72 bytes
    for (entries, delete, replace) in [
        (&unnamed, &one, &one),   // overlapping sets
        (&unnamed, &zero, &zero), // unnamed addition
        (&full, &zero, &one),     // named replacement
        (&full, &zero, &zero),    // duplicate addition
    ] {
        fs::write(&path, with_link(entries, &[id, delete, replace].concat())).unwrap();
        refused(&s);
    }
}
