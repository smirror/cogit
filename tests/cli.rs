mod common;

use common::{failure, success, Sandbox};
use std::fs;

#[test]
fn help_and_invalid_commands_do_not_modify_the_work_tree() {
    let s = Sandbox::new();
    for arg in ["help", "--help", "-h"] {
        let help = String::from_utf8(success(s.cogit().arg(arg))).unwrap();
        assert!(help.contains("init") && help.contains("hash-object"));
        assert!(help.contains("Only listed commands are currently implemented"));
    }
    for args in [
        &[][..],
        &["unknown"],
        &["add"],
        &["commit"],
        &["init", "unexpected"],
        &["hash-object"],
        &["hash-object", "missing"],
        &["hash-object", "-w", "file"],
    ] {
        failure(s.cogit().args(args));
    }
    assert_eq!(fs::read_dir(&s.work).unwrap().count(), 0);
}

#[test]
fn init_creates_a_git_readable_repository_and_leaves_git_alone() {
    let s = Sandbox::new();
    let git = s.work.join(".git");
    fs::create_dir(&git).unwrap();
    fs::write(git.join("HEAD"), "untouched").unwrap();
    success(s.cogit().arg("init"));
    let dir = s.work.join(".cogit");
    for name in ["objects", "refs/heads", "refs/tags"] {
        assert!(dir.join(name).is_dir(), "missing {name}");
    }
    assert_eq!(
        fs::read(dir.join("HEAD")).unwrap(),
        b"ref: refs/heads/main\n"
    );
    let exclude = fs::read_to_string(dir.join("info/exclude")).unwrap();
    assert!(!exclude.contains("[core]"));
    assert_eq!(fs::read(git.join("HEAD")).unwrap(), b"untouched");
    assert_eq!(fs::read_dir(git).unwrap().count(), 1);

    assert_eq!(
        success(s.git().args(["symbolic-ref", "HEAD"])),
        b"refs/heads/main\n"
    );
    for (key, value) in [
        ("core.repositoryformatversion", "0"),
        ("core.bare", "false"),
        ("core.filemode", "true"),
        ("core.logallrefupdates", "true"),
    ] {
        assert_eq!(
            success(s.git().args(["config", "--local", "--get", key])),
            format!("{value}\n").as_bytes()
        );
    }
}

#[test]
fn reinit_only_fills_missing_entries() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let dir = s.work.join(".cogit");
    let files = [
        ("HEAD", "ref: refs/heads/topic\n"),
        (
            "refs/heads/topic",
            "0123456789012345678901234567890123456789\n",
        ),
        ("objects/existing", "keep this object"),
        ("config", "[core]\n\tfilemode = false\n"),
        ("info/exclude", "*.tmp\n"),
    ];
    for (name, contents) in files {
        fs::write(dir.join(name), contents).unwrap();
    }
    fs::remove_dir(dir.join("refs/tags")).unwrap();
    success(s.cogit().arg("init"));
    for (name, contents) in files {
        assert_eq!(fs::read(dir.join(name)).unwrap(), contents.as_bytes());
    }
    assert!(dir.join("refs/tags").is_dir());
    assert!(!s.work.join(".git").exists());
}

#[test]
fn init_reports_file_and_directory_collisions_without_overwriting() {
    for path in [".cogit", ".cogit/objects", ".cogit/refs/heads"] {
        let s = Sandbox::new();
        let conflict = s.work.join(path);
        fs::create_dir_all(conflict.parent().unwrap()).unwrap();
        fs::write(&conflict, "original").unwrap();
        failure(s.cogit().arg("init"));
        assert_eq!(fs::read(conflict).unwrap(), b"original");
        assert!(!s.work.join(".cogit/HEAD").exists());
    }
    for path in ["HEAD", "config", "info/exclude"] {
        let s = Sandbox::new();
        let conflict = s.work.join(".cogit").join(path);
        fs::create_dir_all(&conflict).unwrap();
        failure(s.cogit().arg("init"));
        assert!(conflict.is_dir());
        assert!(!s.work.join(".cogit/objects").exists());
    }
}

#[cfg(unix)]
#[test]
fn init_cannot_redirect_writes_into_git() {
    use std::os::unix::fs::symlink;

    for path in [".cogit", ".cogit/refs", ".cogit/info/exclude"] {
        let s = Sandbox::new();
        let git = s.work.join(".git");
        fs::create_dir(&git).unwrap();
        let link = s.work.join(path);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&git, link).unwrap();
        failure(s.cogit().arg("init"));
        failure(s.cogit().current_dir(&git).arg("init"));
        assert_eq!(fs::read_dir(git).unwrap().count(), 0);
    }
}

#[test]
fn hash_object_reads_text_without_initialization_and_reports_invalid_inputs() {
    let s = Sandbox::new();
    fs::write(s.work.join("file"), "hello\n").unwrap();
    assert_eq!(
        success(s.cogit().args(["hash-object", "file"])),
        b"ce013625030ba8dba906f756967f9e9ca394464a\n"
    );
    fs::write(s.work.join("invalid"), [0xff]).unwrap();
    failure(s.cogit().args(["hash-object", "invalid"]));
    failure(s.cogit().args(["hash-object", "."]));
    assert!(!s.work.join(".cogit").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn hash_object_accepts_non_utf8_file_names() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let s = Sandbox::new();
    let name = OsStr::from_bytes(b"file-\xff");
    fs::write(s.work.join(name), "hello\n").unwrap();
    assert_eq!(
        success(s.cogit().arg("hash-object").arg(name)),
        b"ce013625030ba8dba906f756967f9e9ca394464a\n"
    );
}

#[cfg(unix)]
#[test]
fn hash_object_rejects_symlinks() {
    let s = Sandbox::new();
    fs::write(s.work.join("file"), "hello\n").unwrap();
    std::os::unix::fs::symlink("file", s.work.join("link")).unwrap();
    failure(s.cogit().args(["hash-object", "link"]));
}
