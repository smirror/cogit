mod common;

use common::{failure, success, success_with_input, Sandbox};
use std::fs;

#[test]
fn usage_and_repository_errors_have_distinct_exit_codes() {
    let s = Sandbox::new();
    for (command, code) in [("no-such-command", 2), ("status", 1)] {
        let result = s.cogit().arg(command).output().unwrap();
        assert_eq!(result.status.code(), Some(code), "{command}");
        assert!(result.stdout.is_empty());
        assert!(!result.stderr.is_empty());
    }
    assert_eq!(fs::read_dir(&s.work).unwrap().count(), 0);
}

#[test]
fn grouped_help_and_completion_scripts_work_without_a_repository() {
    let s = Sandbox::new();
    let help = String::from_utf8(success(s.cogit().arg("--help"))).unwrap();
    let (daily, rest) = help.split_once("Learning Git storage:").unwrap();
    let (learning, maintenance) = rest.split_once("Maintenance:").unwrap();
    assert!(
        daily.contains("Daily work:") && daily.contains("shelve") && !daily.contains("hash-object")
    );
    assert!(
        learning.contains("hash-object")
            && maintenance.contains("check")
            && maintenance.contains("recover")
    );
    for shell in ["bash", "zsh"] {
        let out = String::from_utf8(success(s.cogit().args(["completions", shell]))).unwrap();
        assert!(out.contains("_cogit") && out.contains("unshelve") && out.contains("--preview"));
    }
    failure(s.cogit().args(["completions", "unknown"]));
    let err = s.cogit().args(["undo"]).output().unwrap();
    assert!(!err.status.success() && String::from_utf8_lossy(&err.stderr).contains("init"));
    assert_eq!(std::fs::read_dir(&s.work).unwrap().count(), 0);
}

#[test]
fn help_and_invalid_commands_do_not_modify_the_work_tree() {
    let s = Sandbox::new();
    for arg in ["help", "--help", "-h"] {
        let help = String::from_utf8(success(s.cogit().arg(arg))).unwrap();
        assert!(help.contains("init") && help.contains("hash-object"));
        assert!(help.contains("cat-file"));
        assert!(help.contains("alias: hash") && help.contains("alias: cat"));
        assert!(help.contains("multi-pack-index  "));
        assert!(help.contains("git add -N → cogit track"));
        assert!(help.contains("git commit -a → cogit save"));
        assert!(help.contains("git add → cogit pick"));
    }
    for args in [
        &[][..],
        &["unknown"],
        &["add"],
        &["commit"],
        &["init", "unexpected"],
        &["hash-object"],
        &["hash-object", "missing"],
        &["cat-file"],
        &["cat-file", "-p"],
        &[
            "cat-file",
            "-t",
            "-s",
            "0000000000000000000000000000000000000000",
        ],
        &["cat-file", "-p", "not-an-object-id"],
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
fn hash_object_reads_binary_without_initialization_and_writes_only_with_write_flag() {
    let s = Sandbox::new();
    fs::write(s.work.join("text"), "日本語のテキスト\n").unwrap();
    assert_eq!(
        success(s.cogit().args(["hash-object", "text"])),
        success(s.git_raw().args(["hash-object", "--no-filters", "text"]))
    );
    let content = [0, 0xff, b'a', 0, 0x80, b'\n'];
    fs::write(s.work.join("file"), content).unwrap();
    let expected = success(s.git_raw().args(["hash-object", "--no-filters", "file"]));
    assert_eq!(success(s.cogit().args(["hash-object", "file"])), expected);
    assert_eq!(success(s.cogit().args(["hash", "file"])), expected);
    assert!(!s.work.join(".cogit").exists());

    failure(s.cogit().args(["hash-object", "-w", "file"]));
    assert!(!s.work.join(".cogit").exists());
    success(s.cogit().arg("init"));
    let oid = String::from_utf8(expected.clone()).unwrap();
    let hex = oid.trim();
    let object = s
        .work
        .join(".cogit/objects")
        .join(&hex[..2])
        .join(&hex[2..]);
    assert_eq!(success(s.cogit().args(["hash-object", "file"])), expected);
    assert!(!object.exists(), "hash-object stored data without -w");
    assert_eq!(success(s.cogit().args(["hash", "-w", "file"])), expected);
    assert_eq!(
        success(s.git().args(["cat-file", "blob", oid.trim()])),
        content
    );
    assert!(object.is_file());
}

#[test]
fn cat_file_reports_type_and_size_and_prints_blob_bytes_exactly() {
    let s = Sandbox::new();
    failure(
        s.cogit()
            .args(["cat-file", "-t", "0000000000000000000000000000000000000000"]),
    );
    success(s.cogit().arg("init"));
    let content = [0, 0xff, b'x'];
    fs::write(s.work.join("binary"), content).unwrap();
    let oid = String::from_utf8(success(s.cogit().args(["hash-object", "-w", "binary"])))
        .unwrap()
        .trim()
        .to_owned();

    assert_eq!(success(s.cogit().args(["cat-file", "-t", &oid])), b"blob\n");
    assert_eq!(success(s.cogit().args(["cat", "-t", &oid])), b"blob\n");
    assert_eq!(success(s.cogit().args(["cat-file", "-s", &oid])), b"3\n");
    assert_eq!(success(s.cogit().args(["cat", "-s", &oid])), b"3\n");
    assert_eq!(success(s.cogit().args(["cat-file", "-p", &oid])), content);
    assert_eq!(success(s.cogit().args(["cat", "-p", &oid])), content);
    failure(s.cogit().args(["cat-file", "-t", &"0".repeat(40)]));

    let native_content = b"created by native Git\0\xff";
    let mut native_write = s.git();
    native_write.args(["hash-object", "-w", "--no-filters", "--stdin"]);
    let native_oid = String::from_utf8(success_with_input(&mut native_write, native_content))
        .unwrap()
        .trim()
        .to_owned();
    assert_eq!(
        success(s.cogit().args(["cat-file", "-p", &native_oid])),
        native_content
    );
}

#[test]
fn cat_file_rejects_a_blob_with_a_truncated_zlib_checksum() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::write(s.work.join("blob"), b"the object body remains intact").unwrap();
    let oid = String::from_utf8(success(s.cogit().args(["hash-object", "-w", "blob"])))
        .unwrap()
        .trim()
        .to_owned();
    let path = s
        .work
        .join(".cogit/objects")
        .join(&oid[..2])
        .join(&oid[2..]);
    let mut compressed = fs::read(&path).unwrap();
    assert!(compressed.len() > 4);
    compressed.truncate(compressed.len() - 4);
    fs::write(path, compressed).unwrap();

    failure(s.cogit().args(["cat-file", "-p", &oid]));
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
