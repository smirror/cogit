mod common;
use common::{failure, success, Sandbox};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

fn put(s: &Sandbox, path: &str, bytes: &[u8]) {
    let file = s.work.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, bytes).unwrap();
}

fn files(s: &Sandbox) -> std::collections::BTreeMap<PathBuf, (u32, Vec<u8>)> {
    let mut pending = vec![s.work.clone()];
    let mut result = std::collections::BTreeMap::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            if p.ends_with(".cogit") || p.ends_with(".git") {
                continue;
            }
            if p.is_dir() {
                pending.push(p);
            } else {
                result.insert(
                    p.strip_prefix(&s.work).unwrap().to_owned(),
                    (
                        fs::metadata(&p).unwrap().permissions().mode() & 0o111,
                        fs::read(p).unwrap(),
                    ),
                );
            }
        }
    }
    result
}

/// Same identity, timestamp, parent, message, paths and bytes. Git builds its
/// objects in an independent repository, never in the cogit object store.
fn compare(c: &Sandbox, g: &Sandbox, msg: &str, paths: &[&str]) {
    let before = files(c);
    assert_eq!(before, files(g));
    success(g.git_raw().args(["add", "-A", "--"]).args(paths));
    success(g.git_raw().args(["commit", "-qm", msg]));
    success(c.cogit().args(["save", msg]).args(paths));
    for args in [
        &["rev-parse", "HEAD"][..],
        &["rev-parse", "HEAD^{tree}"],
        &["ls-tree", "-rz", "HEAD"],
        &["ls-files", "--stage", "-z"],
    ] {
        assert_eq!(
            success(c.git().args(args)),
            success(g.git_raw().args(args)),
            "{msg}: {args:?}"
        );
    }
    assert_eq!(before, files(c));
    assert_eq!(before, files(g));
    assert_eq!(
        fs::read(c.work.join(".git/marker")).unwrap(),
        b"leave alone"
    );
    assert_eq!(fs::read_dir(c.work.join(".git")).unwrap().count(), 1);
}

#[test]
fn git_ids_and_index_match_across_partial_changes_and_prefix_boundaries() {
    let c = Sandbox::new();
    let g = Sandbox::new();
    success(c.cogit().arg("init"));
    put(&c, ".git/marker", b"leave alone");
    success(g.git_raw().args(["init", "-qb", "main"]));
    for s in [&c, &g] {
        for p in [
            "dir/a",
            "dir/sub/b",
            "dir/sub/c",
            "dir-other",
            "dir.abc",
            "dir0",
            "dir0x/a",
            "old/last",
            "stable/bin",
        ] {
            put(s, p, p.as_bytes());
        }
    }
    success(c.cogit().args(["track", "."]));
    compare(&c, &g, "root", &["."]);
    for s in [&c, &g] {
        put(s, "dir/sub/b", b"binary\0\xff");
        put(s, "dir/sub/c", b"two");
        put(s, "dir/sub/new", b"three");
        put(s, "dir-other", b"not selected");
        put(s, "dir0x/a", b"also not selected");
        fs::set_permissions(s.work.join("dir/a"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_file(s.work.join("old/last")).unwrap();
    }
    success(c.cogit().args(["track", "dir/sub/new"]));
    compare(&c, &g, "changes", &["dir", "dir/sub", "old"]);
    success(c.cogit().args(["mv", "dir/sub/b", "moved/b"]));
    fs::create_dir(g.work.join("moved")).unwrap();
    fs::rename(g.work.join("dir/sub/b"), g.work.join("moved/b")).unwrap();
    compare(&c, &g, "both ends", &["dir/sub/b", "moved/b"]);
    compare(&c, &g, "rest", &[]);
    success(c.git().args(["fsck", "--full", "--strict"]));
}

#[test]
fn replacing_a_file_with_a_directory_and_back_matches_git() {
    let c = Sandbox::new();
    let g = Sandbox::new();
    success(c.cogit().arg("init"));
    put(&c, ".git/marker", b"leave alone");
    success(g.git_raw().args(["init", "-qb", "main"]));
    for s in [&c, &g] {
        put(s, "p", b"original");
        put(s, "p0", b"neighbor");
    }
    success(c.cogit().args(["track", "."]));
    compare(&c, &g, "root", &[]);
    success(c.cogit().args(["forget", "p"]));
    for s in [&c, &g] {
        fs::remove_file(s.work.join("p")).unwrap();
        put(s, "p/x", b"inner");
    }
    success(c.cogit().args(["track", "p"]));
    compare(&c, &g, "directory", &["p"]);
    success(c.cogit().args(["forget", "p"]));
    for s in [&c, &g] {
        fs::remove_file(s.work.join("p/x")).unwrap();
        fs::remove_dir(s.work.join("p")).unwrap();
        put(s, "p", b"returned");
    }
    success(c.cogit().args(["track", "p"]));
    compare(&c, &g, "file", &["p"]);
}

#[test]
fn a_competing_process_cannot_publish_a_mixed_save() {
    use cogit::{repository::Repository, workspace::Workspace};
    for action in ["pick", "save", "switch", "edit", "missing-index"] {
        let s = Sandbox::new();
        success(s.cogit().arg("init"));
        put(&s, "a", b"saved");
        put(&s, "b", b"other");
        success(s.cogit().args(["track", "."]));
        success(s.cogit().args(["save", "base"]));
        success(s.cogit().args(["branch", "twin"]));
        let repo = Repository::discover(&s.work).unwrap();
        let state = || {
            (
                repo.resolve_ref("HEAD").unwrap(),
                fs::read(s.work.join(".cogit/index")).ok(),
                fs::read(s.work.join(".cogit/operations")).unwrap(),
                files(&s),
            )
        };
        let mut competing = None;
        let result =
            Workspace::begin(&repo)
                .unwrap()
                .prepare_and_save(&[b"a".to_vec()], |head, index| {
                    match action {
                        "switch" => {
                            success(s.cogit().args(["switch", "twin"]));
                        }
                        "pick" => {
                            put(&s, "b", b"picked");
                            success(s.cogit().args(["pick", "b"]));
                        }
                        "save" => {
                            put(&s, "b", b"saved by other");
                            success(s.cogit().args(["save", "other", "b"]));
                        }
                        "edit" => put(&s, "a", b"edited during save"),
                        _ => fs::rename(s.work.join(".cogit/index"), s.work.join(".cogit/backup"))
                            .unwrap(),
                    }
                    competing = Some(state());
                    Ok((head.id.unwrap(), index.clone()))
                });
        assert!(result.is_err(), "{action}");
        assert_eq!(state(), competing.unwrap());
        assert!(!s.work.join(".cogit/worktree-recovery").exists());
    }
}

#[test]
fn both_halves_of_a_medium_save_must_validate_before_publication() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let names: Vec<_> = (0..512).map(|i| format!("f{i:03}")).collect();
    for name in &names {
        put(&s, name, name.as_bytes());
    }
    success(s.git().args(["update-index", "--add", "--"]).args(&names));
    // A background repack can prune the very loose copy under test and
    // leave a valid packed fallback. Keep this fixture loose throughout.
    success(s.git().args([
        "-c",
        "maintenance.auto=false",
        "-c",
        "gc.auto=0",
        "commit",
        "-m",
        "base",
    ]));
    put(&s, "f100", b"selected");
    let meta = s.work.join(".cogit");
    let state = || {
        [
            "refs/heads/main",
            "index",
            "logs/HEAD",
            "logs/refs/heads/main",
            "operations",
        ]
        .map(|file| fs::read(meta.join(file)).ok())
    };
    let before = state();
    for path in ["f000", "f255", "f256", "f511"] {
        let id = String::from_utf8(success(
            s.git().args(["rev-parse", &format!("HEAD:{path}")]),
        ))
        .unwrap();
        let id = id.trim();
        let object = meta.join("objects").join(&id[..2]).join(&id[2..]);
        let original = meta.join("aside");
        fs::rename(&object, &original).unwrap();
        fs::write(&object, b"corrupt").unwrap();
        assert_eq!(fs::read(&object).unwrap(), b"corrupt");
        failure(s.cogit().args(["cat-file", "-p", id]));
        let attempt = s
            .cogit()
            .args(["save", "partial", "f100"])
            .output()
            .unwrap();
        assert!(
            !attempt.status.success(),
            "accepted corrupt {path} ({id}): {attempt:?}"
        );
        assert!(attempt.stdout.is_empty());
        let message = String::from_utf8_lossy(&attempt.stderr);
        assert!(
            !message.is_empty() && !message.contains("panicked"),
            "{attempt:?}"
        );
        assert_eq!(fs::read(&object).unwrap(), b"corrupt");
        assert_eq!(state(), before);
        assert_eq!(fs::read(s.work.join("f100")).unwrap(), b"selected");
        assert!(!meta.join("worktree-recovery").exists());
        fs::rename(original, object).unwrap();
    }
    success(s.cogit().args(["save", "partial", "f100"]));
    assert_eq!(success(s.git().args(["show", "HEAD:f100"])), b"selected");
}

#[test]
fn unselected_picks_missing_index_and_bad_objects_leave_state_intact() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    put(&s, "picked", b"old");
    put(&s, "other/kept", b"must check");
    success(s.cogit().args(["track", "."]));
    success(s.cogit().args(["save", "root"]));
    put(&s, "picked", b"stage");
    success(s.cogit().args(["pick", "picked"]));
    put(&s, "picked", b"later");
    put(&s, "other/kept", b"local");
    let state = || {
        (
            success(s.git().args(["rev-parse", "HEAD"])),
            fs::read(s.work.join(".cogit/index")).ok(),
            fs::read(s.work.join(".cogit/operations")).unwrap(),
            files(&s),
        )
    };
    let before = state();
    failure(s.cogit().args(["save", "partial", "other"]));
    assert_eq!(state(), before);
    success(s.cogit().args(["unpick", "picked"]));
    for rev in ["HEAD:other/kept", "HEAD:other", "index"] {
        let dir = s.work.join(".cogit");
        let path = if rev == "index" {
            dir.join("index")
        } else {
            let id = String::from_utf8(success(s.git().args(["rev-parse", rev]))).unwrap();
            let id = id.trim();
            dir.join("objects").join(&id[..2]).join(&id[2..])
        };
        let backup = dir.join("aside");
        fs::rename(&path, &backup).unwrap();
        for corrupt in [false, true] {
            if corrupt {
                fs::write(&path, b"bad").unwrap();
            }
            let before = state();
            failure(s.cogit().args(["save", "partial", "picked"]));
            assert_eq!(state(), before);
            assert!(!dir.join("worktree-recovery").exists());
        }
        fs::rename(backup, path).unwrap();
    }
    success(s.cogit().args(["save", "partial", "picked"]));
    assert_eq!(
        success(s.git().args(["show", "HEAD:other/kept"])),
        b"must check"
    );
}
