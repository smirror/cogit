mod common;
use common::{failure, success, success_with_input, Sandbox};
use sha1::{Digest, Sha1};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const SET: [&str; 5] = [
    "sparse-checkout",
    "set",
    "--sparse-index",
    "keep/in",
    "other",
];
const PHYSICAL: [&str; 4] = ["ls-files", "--sparse", "-s", "-z"];
const TAGS: &[u8] = b"S hide/\nH keep/in/a\nH keep/in/z\nS keep/inner/\nH other/d\n";
const SDIR: &[u8] = b"sdir\0\0\0\0";
const PATTERNS: &str = ".cogit/info/sparse-checkout";

fn repo() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for name in [
        "hide/a",
        "hide/sub/b",
        "keep/in/a",
        "keep/in/z",
        "keep/inner/c",
        "other/d",
    ] {
        let path = s.work.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, name).unwrap();
    }
    fs::set_permissions(s.work.join("hide/sub/b"), fs::Permissions::from_mode(0o755)).unwrap();
    success(s.cogit().args(["track", "."]));
    success(s.cogit().args(["save", "base"]));
    // read-tree -mu will not remove paths with zeroed stat hints.
    success(s.git().args(["update-index", "--refresh"]));
    s
}

fn index(s: &Sandbox) -> Vec<u8> {
    fs::read(s.work.join(".cogit/index")).unwrap()
}

// Use Git's cone machinery without enabling extensions.worktreeConfig in
// the format-0 lab. Empty directories left by cogit must not trigger Git's
// automatic expansion when inspecting the physical index.
fn cone(s: &Sandbox) -> Command {
    fs::write(
        s.work.join(PATTERNS),
        b"/*\n!/*/\n/keep/\n!/keep/*/\n/keep/in/\n/other/\n",
    )
    .unwrap();
    let mut git = s.git();
    for setting in [
        "core.sparseCheckout=true",
        "core.sparseCheckoutCone=true",
        "index.sparse=true",
        "sparse.expectFilesOutsideOfPatterns=true",
    ] {
        git.args(["-c", setting]);
    }
    git
}

fn native() -> Sandbox {
    let s = repo();
    success(cone(&s).args(["read-tree", "-mu", "HEAD"]));
    assert_eq!(success(cone(&s).args(["ls-files", "--sparse", "-t"])), TAGS);
    assert!(!s.work.join("hide/a").exists());
    s
}

fn check_sparse(s: &Sandbox) -> Vec<u8> {
    let before = index(s);
    assert_eq!(&before[8..12], &5u32.to_be_bytes());
    assert!(before.windows(SDIR.len()).any(|w| w == SDIR));
    assert_eq!(
        success(s.cogit().args(["ls-files", "--sparse", "-t"])),
        TAGS
    );
    let physical = success(cone(s).args(PHYSICAL));
    assert_eq!(success(s.cogit().args(PHYSICAL)), physical);
    let expanded = ["ls-files", "-tsz"];
    assert_eq!(
        success(s.cogit().args(expanded)),
        success(cone(s).args(expanded))
    );
    assert_eq!(index(s), before);
    physical
}

fn check_tree(s: &Sandbox) -> Vec<u8> {
    // Git may write a cache-tree. Don't let it repair the index under test.
    let oracle = s.work.join(".cogit/oracle");
    fs::write(&oracle, index(s)).unwrap();
    let git = success(cone(s).env("GIT_INDEX_FILE", &oracle).arg("write-tree"));
    fs::remove_file(oracle).unwrap();
    assert_eq!(success(s.cogit().arg("write-tree")), git);
    git
}

#[test]
fn native_cone_index_survives_v4_refresh_and_visible_updates() {
    let s = native();
    let base = check_sparse(&s);
    assert!(success(s.cogit().arg("status")).is_empty());
    assert_eq!(
        check_tree(&s),
        success(s.git().args(["rev-parse", "HEAD^{tree}"]))
    );
    success(cone(&s).args(["update-index", "--index-version=4"]));
    assert_eq!(index(&s)[7], 4);
    success(s.cogit().args(["update-index", "--refresh"]));
    assert_eq!(check_sparse(&s), base);
    fs::write(s.work.join("keep/in/a"), b"staged").unwrap();
    success(s.cogit().args(["add", "keep/in/a"]));
    let edited = check_sparse(&s);
    assert_ne!(edited, base);
    assert_ne!(
        check_tree(&s),
        success(s.git().args(["rev-parse", "HEAD^{tree}"]))
    );
    assert_eq!(index(&s)[7], 4);
    success(s.cogit().args(["update-index", "--index-version=2"]));
    assert_eq!(index(&s)[7], 3);
    assert_eq!(check_sparse(&s), edited);
    assert!(!s.work.join("hide/sub/b").exists());
}

#[test]
fn adding_a_visible_child_expands_only_its_own_directory() {
    let s = native();
    fs::create_dir_all(s.work.join("hide")).unwrap();
    fs::write(s.work.join("hide/new"), b"addition").unwrap();
    success(s.cogit().args(["add", "hide/new"]));
    assert_eq!(
        success(s.cogit().args(["ls-files", "--sparse", "-t"])),
        b"S hide/a\nH hide/new\nS hide/sub/b\nH keep/in/a\nH keep/in/z\nS keep/inner/\nH other/d\n"
    );
    assert_eq!(
        success(s.cogit().args(PHYSICAL)),
        success(cone(&s).args(PHYSICAL))
    );
    let tree = String::from_utf8(check_tree(&s)).unwrap();
    assert_eq!(
        success(s.git().args(["show", &format!("{}:hide/new", tree.trim())])),
        b"addition"
    );
    assert!(!s.work.join("hide/a").exists());
}

#[test]
fn layout_only_changes_keep_skip_flags_and_disable_restores_files() {
    let s = repo();
    let full = success(s.git().args(["ls-files", "-tsz"]));
    success(s.cogit().args(SET));
    let physical = check_sparse(&s);
    assert_eq!(
        check_tree(&s),
        success(s.git().args(["rev-parse", "HEAD^{tree}"]))
    );
    let expanded = success(cone(&s).args(["ls-files", "-tsz"]));
    success(s.cogit().args([
        "sparse-checkout",
        "set",
        "--no-sparse-index",
        "keep/in",
        "other",
    ]));
    assert!(!index(&s).windows(SDIR.len()).any(|w| w == SDIR));
    assert_eq!(
        success(s.cogit().args(["ls-files", "--sparse", "-tsz"])),
        expanded
    );
    assert_eq!(success(s.git().args(["ls-files", "-tsz"])), expanded);
    assert!(!s.work.join("hide/sub/b").exists());
    success(s.cogit().args(SET));
    assert_eq!(check_sparse(&s), physical);
    success(s.cogit().args(["sparse-checkout", "disable"]));
    assert!(!index(&s).windows(SDIR.len()).any(|w| w == SDIR));
    assert_eq!(success(s.git().args(["ls-files", "-tsz"])), full);
    let path = s.work.join("hide/sub/b");
    assert_eq!(fs::read(&path).unwrap(), b"hide/sub/b");
    assert_ne!(fs::metadata(path).unwrap().permissions().mode() & 0o100, 0);
    assert_eq!(
        fs::read(s.work.join("keep/inner/c")).unwrap(),
        b"keep/inner/c"
    );
}

#[test]
fn save_gc_undo_and_redo_keep_collapsed_subtrees() {
    let s = native();
    let original = check_sparse(&s);
    failure(s.cogit().args(["save", "explicit", "hide/a"]));
    failure(s.cogit().args(["forget", "hide/a"]));
    fs::write(s.work.join("other/d"), b"visible edit").unwrap();
    success(s.cogit().args(["save", "visible"]));
    let edited = check_sparse(&s);
    assert_ne!(original, edited);
    assert_eq!(
        success(s.git().args(["show", "HEAD:hide/sub/b"])),
        b"hide/sub/b"
    );
    // The Git-only patterns file is outside cogit's closed GC inventory.
    fs::remove_file(s.work.join(PATTERNS)).unwrap();
    success(s.cogit().args(["gc", "--apply"]));
    success(s.cogit().arg("undo"));
    assert_eq!(check_sparse(&s), original);
    success(s.cogit().arg("redo"));
    assert_eq!(check_sparse(&s), edited);
    assert!(!s.work.join("hide/a").exists());
}

fn write_index(s: &Sandbox, mut data: Vec<u8>) {
    data.extend(Sha1::digest(&data));
    fs::write(s.work.join(".cogit/index"), data).unwrap();
}

#[test]
fn gc_traces_the_index_only_directory_not_just_its_expanded_blobs() {
    let s = repo();
    fs::write(s.work.join("hide/sub/b"), b"index only").unwrap();
    success(s.git().args(["add", "hide/sub/b"]));
    let tree = String::from_utf8(success(s.git().arg("write-tree"))).unwrap();
    success(cone(&s).args(["read-tree", "-mu", tree.trim()]));
    let native = index(&s);
    // Drop Git's optional TREE so neither a ref nor a cache points at hide/.
    let end = native.windows(4).rposition(|w| w == b"TREE").unwrap();
    write_index(&s, [&native[..end], SDIR].concat());
    let physical = check_sparse(&s);
    let hidden = hex::encode(&native[12 + 40..12 + 60]);
    assert_ne!(
        success(s.git().args(["rev-parse", "HEAD:hide"])),
        format!("{hidden}\n").as_bytes()
    );
    fs::remove_file(s.work.join(PATTERNS)).unwrap();
    success(s.cogit().args(["gc", "--apply"]));
    assert_eq!(
        success(s.git().args(["show", &format!("{hidden}:sub/b")])),
        b"index only"
    );
    assert_eq!(check_sparse(&s), physical);
}

#[test]
fn split_and_sparse_directory_layouts_are_mutually_exclusive() {
    let s = repo();
    success(s.cogit().args(["update-index", "--split-index"]));
    let split = index(&s);
    failure(s.cogit().args(SET));
    assert_eq!(index(&s), split);
    assert_eq!(fs::read(s.work.join("hide/a")).unwrap(), b"hide/a");
    success(s.cogit().args(["update-index", "--no-split-index"]));
    success(s.cogit().args(SET));
    let sparse = index(&s);
    failure(s.cogit().args(["update-index", "--split-index"]));
    assert_eq!(index(&s), sparse);
    assert!(!s.work.join(".cogit/index.lock").exists());
}

fn refused(s: &Sandbox, data: Vec<u8>) {
    write_index(s, data);
    let bad = index(s);
    failure(s.cogit().arg("ls-files"));
    failure(s.cogit().arg("write-tree"));
    failure(s.cogit().args(["gc", "--apply"]));
    assert_eq!(index(s), bad);
    assert!(!s.work.join(".cogit/index.lock").exists());
}

#[test]
fn malformed_sdir_and_overlapping_or_invalid_directory_records_are_rejected() {
    let s = native();
    fs::remove_file(s.work.join(PATTERNS)).unwrap();
    let good = index(&s);
    let body = &good[..good.len() - 20];
    let without = body.strip_suffix(SDIR).unwrap();
    refused(&s, without.to_vec());
    refused(&s, [body, SDIR].concat());
    refused(&s, [without, b"sdir\0\0\0\x01x"].concat());
    refused(&s, [body, b"link\0\0\0\x14", &[0; 20]].concat());

    // Git's first v3 record is the 72-byte extended entry for hide/.
    assert_eq!(&body[12 + 64..12 + 69], b"hide/");
    assert_eq!(&body[12 + 72 + 62..12 + 72 + 71], b"keep/in/a");
    for (offset, replacement) in [
        (60, &b"\x50\x05"[..]),  // stage 1
        (62, b"\x20\0"),         // intent instead of skip-worktree
        (64, b"hideX"),          // no trailing slash
        (64, b"../x/"),          // unsafe component
        (72 + 62, b"hide/file"), // physical child alongside its parent
    ] {
        let mut bad = body.to_vec();
        bad[12 + offset..12 + offset + replacement.len()].copy_from_slice(replacement);
        refused(&s, bad);
    }
}

#[test]
fn missing_wrong_type_and_malformed_trees_cannot_be_masked_by_the_cache() {
    let s = native();
    fs::remove_file(s.work.join(PATTERNS)).unwrap();
    let good = index(&s);
    let blob = success(s.git().args(["rev-parse", "HEAD:hide/a"]));
    let tree = success_with_input(
        s.git()
            .args(["hash-object", "--literally", "-t", "tree", "-w", "--stdin"]),
        b"malformed",
    );
    for id in [
        vec![0x55; 20],
        hex::decode(&blob[..40]).unwrap(),
        hex::decode(&tree[..40]).unwrap(),
    ] {
        let mut bad = good[..good.len() - 20].to_vec();
        bad[12 + 40..12 + 60].copy_from_slice(&id);
        refused(&s, bad);
    }
}

#[test]
fn lock_dirty_removal_and_late_arrival_never_partially_change_the_checkout() {
    let s = repo();
    let before = index(&s);
    let path = s.work.join("hide/sub/b");
    fs::write(&path, b"private edit").unwrap();
    failure(s.cogit().args(SET));
    assert_eq!(index(&s), before);
    assert_eq!(fs::read(&path).unwrap(), b"private edit");
    assert!(s.work.join("hide/a").exists());
    fs::write(&path, b"hide/sub/b").unwrap();
    success(s.cogit().args(SET));
    let sparse = index(&s);
    let lock = s.work.join(".cogit/index.lock");
    fs::write(&lock, b"busy").unwrap();
    failure(s.cogit().args(["sparse-checkout", "disable"]));
    assert_eq!(index(&s), sparse);
    assert_eq!(fs::read(&lock).unwrap(), b"busy");
    assert!(!path.exists());
    fs::remove_file(lock).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"late arrival").unwrap();
    failure(s.cogit().args(["sparse-checkout", "disable"]));
    assert_eq!(index(&s), sparse);
    assert_eq!(fs::read(path).unwrap(), b"late arrival");
    assert!(!s.work.join("hide/a").exists());
    assert!(!s.work.join(".cogit/sparse-transition").exists());
}
