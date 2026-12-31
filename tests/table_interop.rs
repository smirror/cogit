mod common;

use common::{failure, success, Sandbox};
use std::fs;
use std::process::Command;

fn git(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args))).unwrap()
}

fn native() -> Sandbox {
    let s = Sandbox::new();
    git(&s, &["init", "--ref-format=reftable", "-b", "main"]);
    // Keep the original records and tombstones in separate layers.
    git(&s, &["config", "reftable.geometricFactor", "1"]);
    for i in 0..5 {
        git(
            &s,
            &["commit", "--allow-empty", "-m", &format!("commit {i}")],
        );
    }
    s
}

#[test]
fn bisect_expected_rev_survives_compaction() {
    let s = native();
    git(&s, &["bisect", "start", "HEAD", "HEAD~4"]);
    let head = git(&s, &["rev-parse", "HEAD"]);
    assert_eq!(git(&s, &["rev-parse", "BISECT_EXPECTED_REV"]), head);
    assert_eq!(success(s.cogit().args(["rev", "HEAD"])), head.as_bytes());
    success(s.cogit().arg("pack-refs"));
    assert_eq!(git(&s, &["rev-parse", "BISECT_EXPECTED_REV"]), head);
    git(&s, &["bisect", "reset"]);
    git(&s, &["refs", "verify"]);
}

#[test]
fn bisect_reset_tombstones_do_not_block_reads_or_resurrect() {
    let s = native();
    git(&s, &["bisect", "start", "HEAD", "HEAD~4"]);
    git(&s, &["bisect", "reset"]);
    let refs = git(&s, &["for-each-ref", "--include-root-refs"]);
    assert!(!refs.contains("BISECT_EXPECTED_REV"));
    assert_eq!(
        success(s.cogit().arg("show-ref")),
        git(&s, &["show-ref"]).as_bytes()
    );
    success(s.cogit().arg("pack-refs"));
    assert_eq!(git(&s, &["for-each-ref", "--include-root-refs"]), refs);
    git(&s, &["refs", "verify"]);
}

#[test]
fn compact_native_layers_under_small_child_fd_limit() {
    let s = native();
    for i in 0..36 {
        git(&s, &["update-ref", &format!("refs/custom/r{i:02}"), "HEAD"]);
    }
    let dir = s.work.join(".cogit/reftable");
    let list = dir.join("tables.list");
    let before = fs::read_to_string(&list).unwrap();
    assert!(before.lines().count() > 32);
    let refs = git(&s, &["show-ref"]);
    let logs = git(&s, &["reflog", "--all"]);
    // A late collision must unwind all earlier locks without touching the
    // native writer's lock, the manifest, or any source table.
    let foreign = dir.join(format!("{}.lock", before.lines().last().unwrap()));
    fs::write(&foreign, b"native").unwrap();
    failure(s.cogit().arg("pack-refs"));
    assert_eq!(fs::read(&foreign).unwrap(), b"native");
    assert_eq!(fs::read_to_string(&list).unwrap(), before);
    fs::remove_file(foreign).unwrap();

    let exe = s.cogit();
    success(
        Command::new("/bin/sh")
            .current_dir(&s.work)
            .env_clear()
            .envs(exe.get_envs().map(|(key, value)| (key, value.unwrap())))
            .args(["-c", "ulimit -n 32 && exec \"$0\" pack-refs"])
            .arg(exe.get_program()),
    );
    assert_eq!(fs::read_to_string(list).unwrap().lines().count(), 1);
    for name in before.lines() {
        assert!(!dir.join(name).exists());
        assert!(!dir.join(format!("{name}.lock")).exists());
    }
    assert_eq!(git(&s, &["show-ref"]), refs);
    assert_eq!(git(&s, &["reflog", "--all"]), logs);
    git(&s, &["refs", "verify"]);
}
