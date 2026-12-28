mod common;
use common::{failure, success, Sandbox};
use std::fs;
use std::os::unix::fs::PermissionsExt;

fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for name in ["a", "b", "c"] {
        fs::write(s.work.join(name), name).unwrap();
    }
    success(s.cogit().args(["track", "."]));
    success(s.cogit().args(["save", "root"]));
    fs::write(s.work.join("private"), "local").unwrap();
    s
}
#[test]
fn restores_bytes_deletions_permissions_and_tracking_across_processes() {
    let s = setup();
    let w = &s.work;
    failure(s.cogit().arg("shelve"));
    fs::write(w.join("a"), b"different\0\xff").unwrap();
    fs::set_permissions(w.join("a"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_file(w.join("b")).unwrap();
    success(s.cogit().args(["forget", "c"]));
    fs::write(w.join("added"), "fresh").unwrap();
    success(s.cogit().args(["track", "added"]));
    // A forgotten file is untracked, not permission to overwrite it.
    failure(s.cogit().arg("shelve"));
    assert_eq!(fs::read(w.join("c")).unwrap(), b"c");
    fs::rename(w.join("c"), w.join("aside")).unwrap();
    let before = fs::read(w.join(".cogit/index")).unwrap();
    success(s.cogit().arg("shelve"));
    failure(s.cogit().arg("shelve"));
    assert!(!w.join("added").exists());
    for name in ["a", "b", "c"] {
        assert_eq!(fs::read_to_string(w.join(name)).unwrap(), name);
    }
    assert_eq!(success(s.git().arg("ls-files")), b"a\nb\nc\n");
    success(s.cogit().args(["switch", "side"]));
    failure(s.cogit().arg("unshelve"));
    success(s.cogit().args(["switch", "main"]));
    success(s.cogit().arg("unshelve"));
    failure(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(w.join(".cogit/index")).unwrap(), before);
    assert_eq!(fs::read(w.join("added")).unwrap(), b"fresh");
    assert_eq!(fs::read(w.join("a")).unwrap(), b"different\0\xff");
    assert_ne!(
        fs::metadata(w.join("a")).unwrap().permissions().mode() & 0o100,
        0
    );
    assert!(!w.join("b").exists() && !w.join("c").exists());
    assert_eq!(fs::read(w.join("private")).unwrap(), b"local");
    assert_eq!(fs::read(w.join("aside")).unwrap(), b"c");
    success(s.cogit().args(["save", "changes"]));
    success(s.git().args(["fsck", "--strict"]));
}
#[test]
fn collision_edits_locks_and_missing_blob_leave_shelf_available() {
    let s = setup();
    let w = &s.work;
    fs::write(w.join("a"), "saved work").unwrap();
    fs::write(w.join("extra"), "added").unwrap();
    success(s.cogit().args(["track", "extra"]));
    let id = String::from_utf8(success(s.cogit().args(["hash", "a"]))).unwrap();
    let id = id.trim();
    success(s.cogit().arg("shelve"));
    let state = fs::read(w.join(".cogit/operations")).unwrap();
    fs::write(w.join("extra"), "collision").unwrap();
    failure(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"a");
    assert_eq!(fs::read(w.join("extra")).unwrap(), b"collision");
    fs::rename(w.join("extra"), w.join("moved")).unwrap();
    fs::write(w.join("a"), "edit").unwrap();
    failure(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"edit");
    fs::write(w.join("a"), "a").unwrap();
    let lock = w.join(".cogit/HEAD.lock");
    fs::write(&lock, "busy").unwrap();
    failure(s.cogit().arg("unshelve"));
    fs::remove_file(lock).unwrap();
    let path = w.join(".cogit/objects").join(&id[..2]).join(&id[2..]);
    let backup = w.join("safe");
    fs::rename(&path, &backup).unwrap();
    failure(s.cogit().arg("unshelve"));
    fs::rename(&backup, &path).unwrap();
    assert_eq!(fs::read(w.join(".cogit/operations")).unwrap(), state);
    assert_eq!(fs::read(w.join("a")).unwrap(), b"a");
    assert!(!w.join("extra").exists());
    success(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(w.join("a")).unwrap(), b"saved work");
    assert_eq!(fs::read(w.join("extra")).unwrap(), b"added");
}
#[test]
fn shelf_and_cursor_move_together_even_with_legacy_picks() {
    let s = setup();
    let a = s.work.join("a");
    fs::write(&a, "picked").unwrap();
    success(s.cogit().args(["pick", "a"]));
    fs::write(&a, "working").unwrap();
    success(s.cogit().arg("shelve"));
    success(s.cogit().arg("undo"));
    failure(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(&a).unwrap(), b"working");
    success(s.cogit().arg("redo"));
    success(s.cogit().arg("unshelve"));
    success(s.cogit().arg("undo"));
    assert_eq!(fs::read(&a).unwrap(), b"a");
    success(s.cogit().arg("redo"));
    failure(s.cogit().arg("unshelve"));
    success(s.cogit().arg("undo"));
    success(s.cogit().arg("unshelve"));
    failure(s.cogit().arg("redo"));
    assert_eq!(success(s.git().args(["show", ":a"])), b"picked");
    assert_eq!(fs::read(&a).unwrap(), b"working");
}
