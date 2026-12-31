mod common;
use common::{failure, success, Sandbox};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

#[test]
fn selected_paths_and_all_build_the_same_trees_as_git() {
    let s = Sandbox::new();
    let w = &s.work;
    success(s.cogit().arg("init"));
    fs::create_dir_all(w.join("a/b")).unwrap();
    fs::write(w.join("a/b/run"), b"\xff\0").unwrap();
    fs::set_permissions(w.join("a/b/run"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(w.join("a/empty"), b"").unwrap();
    fs::write(w.join("other"), b"old").unwrap();
    fs::write(w.join(".gitignore"), b"*.tmp\nbuild/\n").unwrap();
    fs::write(w.join(".cogit/info/exclude"), b"local\n").unwrap();
    fs::create_dir(w.join("build")).unwrap();
    for p in ["a/x.tmp", "local", "build/file"] {
        fs::write(w.join(p), b"ignore").unwrap();
    }
    success(s.cogit().current_dir(w.join("a")).args(["add", "."]));
    assert_eq!(success(s.cogit().arg("ls-files")), b"a/b/run\na/empty\n");
    failure(s.cogit().args(["add", "local"]));
    for i in 0..2 {
        if i == 1 {
            fs::remove_file(w.join("a/empty")).unwrap();
            fs::write(w.join("other"), "new").unwrap();
        }
        success(s.cogit().args(["add", "-A"]));
        let mut native = s.git();
        native.env("GIT_INDEX_FILE", w.join(".cogit/native"));
        success(native.args(["add", "-A", "--", "a", ".gitignore", "other"]));
        let git = || {
            let mut g = s.git();
            g.env("GIT_INDEX_FILE", w.join(".cogit/native"));
            g
        };
        assert_eq!(
            success(s.cogit().args(["ls-files", "-s"])),
            success(git().args(["ls-files", "-s"]))
        );
        assert_eq!(
            success(s.cogit().arg("write-tree")),
            success(git().arg("write-tree"))
        );
    }
    fs::remove_file(w.join("a/b/run")).unwrap();
    success(s.cogit().args(["add", "a/b/run"]));
    assert_eq!(success(s.cogit().arg("ls-files")), b".gitignore\nother\n");
}

#[test]
fn staging_does_not_import_nested_repositories() {
    for marker in ["directory", "gitfile", "cogit"] {
        let s = Sandbox::new();
        success(s.cogit().arg("init"));
        fs::write(s.work.join("outer"), "one").unwrap();
        let nested = s.work.join("vendor/child");
        fs::create_dir_all(&nested).unwrap();
        match marker {
            "directory" => {
                success(s.git_raw().args(["init", "-q"]).arg(&nested));
            }
            "gitfile" => fs::write(nested.join(".git"), "gitdir: elsewhere\n").unwrap(),
            _ => {
                success(s.cogit().current_dir(&nested).arg("init"));
            }
        }
        fs::write(nested.join("note"), "private").unwrap();
        success(s.cogit().args(["track", "outer"]));
        let index = || fs::read(s.work.join(".cogit/index")).unwrap();
        let before = index();
        for command in ["track", "add"] {
            for path in [".", "vendor", "vendor/child/note"] {
                let out = s.cogit().args([command, path]).output().unwrap();
                assert!(
                    !out.status.success(),
                    "{command} {path} ({marker}) unexpectedly succeeded"
                );
                let err = String::from_utf8_lossy(&out.stderr);
                assert!(
                    err.contains("nested repository") && err.contains("vendor/child"),
                    "{err}"
                );
                assert_eq!(index(), before);
            }
        }
        fs::write(s.work.join(".gitignore"), "vendor/child/\n").unwrap();
        success(s.cogit().args(["track", "."]));
        success(s.cogit().args(["add", "."]));
        assert_eq!(success(s.git().arg("ls-files")), b".gitignore\nouter\n");
        assert_eq!(fs::read(nested.join("note")).unwrap(), b"private");
    }
}

#[test]
fn rm_preflights_all_files_and_preserves_edits() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for p in ["a", "b"] {
        fs::write(s.work.join(p), b"initial").unwrap();
    }
    success(s.cogit().args(["add", "a", "b"]));
    failure(s.cogit().args(["rm", "a"]));
    success(s.git().args(["commit", "-m", "root"]));
    fs::write(s.work.join("b"), b"edited").unwrap();
    failure(s.cogit().args(["rm", "a", "b"]));
    assert_eq!(fs::read(s.work.join("a")).unwrap(), b"initial");
    success(s.cogit().args(["add", "b"]));
    failure(s.cogit().args(["rm", "b"]));
    assert_eq!(fs::read(s.work.join("b")).unwrap(), b"edited");
    success(s.cogit().args(["rm", "a"]));
    assert!(!s.work.join("a").exists());
    assert_eq!(success(s.git().arg("ls-files")), b"b\n");
}

#[test]
fn invalid_selections_symlinks_corruption_and_locks_leave_index_intact() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("file"), "existing").unwrap();
    success(s.cogit().args(["add", "file"]));
    let index = s.work.join(".cogit/index");
    let before = fs::read(&index).unwrap();
    fs::write(s.work.join("file"), "editing").unwrap();
    symlink(s.work.join(".cogit"), s.work.join("out")).unwrap();
    for p in [
        ".git",
        ".cogit/config",
        "../other",
        "/absolute",
        "out",
        "out/config",
        "missing",
    ] {
        failure(s.cogit().args(["add", "file", p]));
        assert_eq!(fs::read(&index).unwrap(), before);
    }
    let lock = index.with_extension("lock");
    fs::write(&lock, "other").unwrap();
    failure(s.cogit().args(["add", "file"]));
    assert_eq!(fs::read(&index).unwrap(), before);
    assert_eq!(fs::read(&lock).unwrap(), b"other");
    fs::remove_file(lock).unwrap();
    fs::write(&index, b"bad").unwrap();
    failure(s.cogit().args(["add", "file"]));
    assert_eq!(fs::read(index).unwrap(), b"bad");
    assert_eq!(fs::read(s.work.join("file")).unwrap(), b"editing");
}
