mod common;

use common::{failure, success, success_with_input, Sandbox};
use std::fs;

fn git(s: &Sandbox, args: &[&str]) -> String {
    String::from_utf8(success(s.git().args(args)))
        .unwrap()
        .trim_end()
        .to_owned()
}

fn convert(s: &mut Sandbox, hash: &str) {
    let target = s.work.with_file_name(hash);
    success(
        s.cogit()
            .args(["convert", &format!("--object-format={hash}")])
            .arg(&target),
    );
    s.work = target;
}

#[test]
fn symbolic_refs_backups_peels_and_history_round_trip() {
    for backend in ["files", "reftable"] {
        let mut s = Sandbox::new();
        success(s.cogit().args(["init", "--ref-format", backend]));
        let tree = String::from_utf8(success_with_input(s.git().arg("mktree"), b"")).unwrap();
        let one = git(&s, &["commit-tree", tree.trim(), "-m", "one"]);
        let two = git(&s, &["commit-tree", tree.trim(), "-p", &one, "-m", "two"]);
        git(&s, &["update-ref", "-m", "first", "HEAD", &one]);
        git(&s, &["tag", "-a", "release", "-m", "one"]);
        git(
            &s,
            &[
                "update-ref",
                "--create-reflog",
                "-m",
                "backup",
                &format!("refs/cogit/backup/{one}"),
                &one,
            ],
        );
        git(&s, &["pack-refs", "--all"]);
        // This loose update shadows the packed main tip in the files backend.
        git(
            &s,
            &["update-ref", "-m", &format!("after {one}"), "HEAD", &two],
        );
        git(&s, &["symbolic-ref", "refs/heads/alias", "refs/heads/main"]);
        let history = ["reflog", "--format=%gn <%ge> %gs", "HEAD"];
        let messages = git(&s, &history);
        for (hash, width) in [("sha256", 64), ("sha1", 40)] {
            convert(&mut s, hash);
            let tip = git(&s, &["rev-parse", "HEAD"]);
            let parent = git(&s, &["rev-parse", "HEAD^"]);
            assert_eq!(tip.len(), width);
            assert_eq!(git(&s, &["symbolic-ref", "HEAD"]), "refs/heads/main");
            assert_eq!(
                git(&s, &["symbolic-ref", "refs/heads/alias"]),
                "refs/heads/main"
            );
            assert_eq!(git(&s, &["rev-parse", "release^{}"]), parent);
            let backup = format!("refs/cogit/backup/{parent}");
            assert_eq!(git(&s, &["rev-parse", &backup]), parent);
            assert_eq!(
                git(&s, &["reflog", "--format=%H %gs", &backup]),
                format!("{parent} backup")
            );
            assert_eq!(git(&s, &history), messages);
            assert_eq!(
                git(&s, &["reflog", "--format=%H", "HEAD"]),
                format!("{tip}\n{parent}")
            );
            if hash == "sha1" {
                assert_eq!(tip, two);
                assert_eq!(parent, one);
            }
            let dir = s.work.join(".cogit");
            if backend == "files" {
                let packed = fs::read_to_string(dir.join("packed-refs")).unwrap();
                assert!(packed.contains(&format!("{parent} refs/heads/main\n")));
                assert!(packed.contains(&format!("refs/tags/release\n^{parent}\n")));
                assert_eq!(
                    fs::read_to_string(dir.join("refs/heads/main")).unwrap(),
                    format!("{tip}\n")
                );
            } else {
                let list = fs::read_to_string(dir.join("reftable/tables.list")).unwrap();
                assert_eq!(list.lines().count(), 1);
                assert!(!dir.join("logs").exists());
            }
        }
    }
}

#[test]
fn detached_head_and_deleted_log_keep_old_only_object_and_exact_suffix() {
    let mut s = Sandbox::new();
    success(s.cogit().arg("init"));
    let tree = String::from_utf8(success_with_input(s.git().arg("mktree"), b"")).unwrap();
    let tip = git(&s, &["commit-tree", tree.trim(), "-m", "detached"]);
    let old = git(&s, &["commit-tree", tree.trim(), "-m", "deleted"]);
    fs::write(s.work.join(".cogit/HEAD"), format!("{tip}\n")).unwrap();
    let path = ".cogit/logs/refs/heads/gone";
    fs::create_dir_all(s.work.join(path).parent().unwrap()).unwrap();
    let suffix = format!("Demo <demo@example.com> 123456789 -0330\tremoved {old}\n");
    let original = format!("{old} {} {suffix}", "0".repeat(40));
    fs::write(s.work.join(path), &original).unwrap();
    convert(&mut s, "sha256");
    let line = fs::read_to_string(s.work.join(path)).unwrap();
    let (mapped, rest) = line.split_once(' ').unwrap();
    assert_eq!(mapped.len(), 64);
    assert_eq!(rest, format!("{} {suffix}", "0".repeat(64)));
    assert_eq!(git(&s, &["show", "-s", "--format=%s", mapped]), "deleted");
    assert_eq!(
        fs::read_to_string(s.work.join(".cogit/HEAD")).unwrap(),
        format!("{}\n", git(&s, &["rev-parse", "HEAD"]))
    );
    convert(&mut s, "sha1");
    assert_eq!(fs::read_to_string(s.work.join(path)).unwrap(), original);
    assert_eq!(git(&s, &["rev-parse", "HEAD"]), tip);
}

#[test]
fn mixed_width_old_log_field_refuses_publication() {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let log = s.work.join(".cogit/logs/HEAD");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let bad = format!(
        "{} {} Demo <demo@example.com> 1 +0000\tdeleted\n",
        "1".repeat(64),
        "0".repeat(40)
    );
    fs::write(&log, &bad).unwrap();
    let target = s.work.with_file_name("sha256");
    failure(
        s.cogit()
            .args(["convert", "--object-format=sha256"])
            .arg(&target),
    );
    assert!(!target.exists());
    assert_eq!(fs::read_to_string(log).unwrap(), bad);
}
