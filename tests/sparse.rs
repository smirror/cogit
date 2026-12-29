mod common;
use common::{failure, success, Sandbox};
use sha1::{Digest, Sha1};
use std::fs;
use std::os::unix::fs::PermissionsExt;

fn repo() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for p in ["left/a", "left/nested/b", "leftover/run", "right/c"] {
        let path = s.work.join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, p).unwrap();
    }
    fs::set_permissions(
        s.work.join("leftover/run"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    success(s.cogit().args(["track", "."]));
    success(s.cogit().args(["save", "base"]));
    s
}
fn index(s: &Sandbox) -> Vec<u8> {
    fs::read(s.work.join(".cogit/index")).unwrap()
}
#[test]
fn sparse_split_and_full_save_keep_the_whole_tree() {
    let s = repo();
    let untracked = s.work.join("right/secret");
    fs::write(&untracked, b"private").unwrap();
    success(s.cogit().args(["update-index", "--split-index"]));
    success(s.cogit().args(["sparse-checkout", "set", "left"]));
    assert_eq!(
        success(s.git().args(["ls-files", "-t"])),
        b"H left/a\nH left/nested/b\nS leftover/run\nS right/c\n"
    );
    assert!(!s.work.join("right/c").exists());
    assert!(!s.work.join("leftover/run").exists());
    assert_eq!(success(s.cogit().arg("status")), b"?? right/secret\n");
    failure(s.cogit().args(["save", "explicit", "right/c"]));
    failure(s.cogit().args(["forget", "right/c"]));
    assert!(!s.work.join(".cogit/worktree-recovery").exists());
    fs::write(s.work.join("left/a"), b"edited").unwrap();
    success(s.cogit().args(["save", "visible"]));
    assert_eq!(success(s.git().args(["show", "HEAD:right/c"])), b"right/c");
    assert_eq!(
        success(s.cogit().arg("write-tree")),
        success(s.git().args(["rev-parse", "HEAD^{tree}"]))
    );
    success(s.cogit().args(["sparse-checkout", "disable"]));
    assert_eq!(fs::read(&untracked).unwrap(), b"private");
    assert_eq!(fs::read(s.work.join("right/c")).unwrap(), b"right/c");
    assert_ne!(
        fs::metadata(s.work.join("leftover/run"))
            .unwrap()
            .permissions()
            .mode()
            & 0o100,
        0
    );
    success(s.git().args(["fsck", "--strict", "--full"]));
}
#[test]
fn no_implicit_overwrite_or_removal_on_sparse_collisions() {
    let s = repo();
    let c = s.work.join("right/c");
    fs::write(&c, b"edit").unwrap();
    let before = index(&s);
    for arg in ["left", "..", "missing", "left/a"] {
        failure(s.cogit().args(["sparse-checkout", "set", arg]));
        assert_eq!(index(&s), before);
        assert_eq!(fs::read(&c).unwrap(), b"edit");
        assert!(s.work.join("leftover/run").exists());
    }
    fs::write(&c, b"right/c").unwrap();
    success(s.cogit().args(["sparse-checkout", "set", "left"]));
    let sparse = index(&s);
    fs::write(&c, b"untracked").unwrap();
    failure(s.cogit().args(["sparse-checkout", "disable"]));
    assert_eq!(index(&s), sparse);
    assert_eq!(fs::read(&c).unwrap(), b"untracked");
    assert!(!s.work.join("leftover/run").exists());
    fs::rename(c, s.work.join("aside")).unwrap();
    success(s.cogit().args(["sparse-checkout", "disable"]));
    assert_eq!(fs::read(s.work.join("aside")).unwrap(), b"untracked");
}
#[test]
fn git_skip_worktree_is_not_an_implicit_deletion() {
    let s = repo();
    let c = s.work.join("right/c");
    success(s.git().args(["update-index", "--skip-worktree", "right/c"]));
    fs::remove_file(&c).unwrap();
    assert!(success(s.cogit().arg("status")).is_empty());
    fs::write(s.work.join("left/a"), b"edit").unwrap();
    success(s.cogit().args(["save", "elsewhere"]));
    assert_eq!(
        success(s.git().args(["ls-files", "-t", "right/c"])),
        b"S right/c\n"
    );
    success(s.cogit().args(["sparse-checkout", "disable"]));
    assert_eq!(fs::read(c).unwrap(), b"right/c");
}
#[test]
fn interrupted_sparse_change_preserves_late_edits_and_can_retry() {
    let s = repo();
    let c = s.work.join("right/c");
    let bytes = index(&s);
    let plan = serde_json::json!({"before":hex::encode(&bytes[bytes.len()-20..]),"after":"0".repeat(40),"hidden":[b"right/c"]});
    let mut data = serde_json::to_vec(&plan).unwrap();
    data.extend(Sha1::digest(&data));
    let journal = s.work.join(".cogit/sparse-transition");
    fs::write(&journal, data).unwrap();
    fs::write(&c, b"later").unwrap();
    failure(s.cogit().args(["save", "blocked"]));
    failure(s.cogit().arg("recover"));
    assert!(journal.exists());
    assert_eq!(fs::read(&c).unwrap(), b"later");
    fs::rename(&c, s.work.join("aside")).unwrap();
    success(s.cogit().arg("recover"));
    assert_eq!(fs::read(c).unwrap(), b"right/c");
    assert!(!journal.exists());
    assert_eq!(index(&s), bytes);
}
