mod common;

use common::{success, Sandbox};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::process::Command;

#[test]
fn rm_registration_suggests_forget_and_read_errors_name_the_path() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    fs::create_dir(s.work.join("sub")).unwrap();
    let file = s.work.join("sub/note");
    fs::write(&file, "keep").unwrap();
    success(s.cogit().args(["track", "sub/note"]));
    let rm_error = || {
        let out = s.cogit().args(["rm", "sub/note"]).output().unwrap();
        assert!(!out.status.success());
        String::from_utf8(out.stderr).unwrap()
    };
    assert!(rm_error().contains("cogit forget"));
    success(s.cogit().args(["forget", "sub/note"]));
    assert_eq!(fs::read(&file).unwrap(), b"keep");
    success(s.cogit().args(["track", "sub/note"]));
    success(s.cogit().args(["save", "base"]));
    fs::remove_file(&file).unwrap();
    symlink("missing", &file).unwrap();
    let error = rm_error();
    assert!(
        error.contains("sub/note") && error.contains("os error"),
        "{error}"
    );
}

#[test]
fn commit_errors_do_not_redirect_to_a_different_save_mode() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for (message, expected) in [("  ", "cogit commit"), ("base", "cogit pick")] {
        let out = s.cogit().args(["commit", "-m", message]).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(
            err.contains(expected) && !err.contains("cogit save"),
            "{err}"
        );
    }
}

#[test]
fn failed_pick_notice_does_not_turn_a_completed_save_into_failure() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let file = s.work.join("note");
    fs::write(&file, "picked").unwrap();
    success(s.cogit().args(["pick", "note"]));
    let id = success(
        s.cogit()
            .args(["save", "base"])
            .stderr(fs::File::open(file).unwrap()),
    );
    assert_eq!(id, success(s.git().args(["rev-parse", "HEAD"])));
}

#[test]
fn converted_directory_respects_child_umask() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for (mask, expected) in [("022", 0o755), ("027", 0o750), ("077", 0o700)] {
        let dest = s.work.with_file_name(mask);
        success(
            Command::new("/bin/sh")
                .current_dir(&s.work)
                .env_clear()
                .args([
                    "-c",
                    "umask \"$1\"; exec \"$2\" convert --object-format=sha256 \"$3\"",
                    "sh",
                    mask,
                    env!("CARGO_BIN_EXE_cogit"),
                ])
                .arg(&dest),
        );
        assert_eq!(
            fs::metadata(dest).unwrap().permissions().mode() & 0o777,
            expected
        );
    }
}
