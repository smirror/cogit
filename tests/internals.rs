//! Cross the format boundaries that a single chapter cannot exercise.
mod common;
use common::{failure, success, Sandbox};
use std::fs;

fn divergence() -> Sandbox {
    let s = Sandbox::new();
    let c = |args: &[&str]| success(s.cogit().args(args));
    c(&["init"]);
    fs::write(s.work.join("a"), b"root").unwrap();
    c(&["track", "a"]);
    c(&["save", "root"]);
    c(&["tag", "-a", "base", "-m", "fixed point"]);
    c(&["switch", "topic"]);
    fs::write(s.work.join("a"), b"topic").unwrap();
    c(&["save", "topic"]);
    c(&["switch", "main"]);
    fs::write(s.work.join("a"), b"main").unwrap();
    c(&["save", "main"]);
    c(&["update-index", "--split-index"]);
    c(&["pack-refs", "--all"]);
    c(&["commit-graph", "write", "--reachable", "--changed-paths"]);
    c(&["gc", "--apply"]);
    success(s.git().args(["commit-graph", "verify"]));
    success(s.git().args(["fsck", "--strict"]));
    s
}

#[test]
fn packed_bases_and_split_conflict_index_survive_a_blocked_checkout() {
    let s = divergence();
    let c = |args: &[&str]| success(s.cogit().args(args));
    let git = |args: &[&str]| success(s.git().args(args));
    let old = git(&["rev-parse", "HEAD"]);
    assert_eq!(
        c(&["merge-base", "main", "topic"]),
        git(&["rev-parse", "base^{}"])
    );
    assert_eq!(c(&["ls-tree", "base"]), git(&["ls-tree", "base"]));
    failure(s.cogit().args(["merge", "--lines", "topic"]));
    let unmerged = git(&["ls-files", "-u"]);
    assert_eq!(unmerged, c(&["ls-files", "--stage"]));
    for args in [
        ["gc", "--apply"],
        ["cherry-pick", "topic"],
        ["sparse-checkout", "disable"],
        ["save", "oops"],
    ] {
        failure(s.cogit().args(args));
    }
    assert_eq!(unmerged, git(&["ls-files", "-u"]));
    c(&["resolve", "a", "--take", "theirs"]);
    let lock = s.work.join(".cogit/HEAD.lock");
    fs::write(&lock, b"foreign").unwrap();
    failure(s.cogit().args(["merge", "--continue"]));
    assert_eq!(fs::read(&lock).unwrap(), b"foreign");
    assert_eq!(git(&["rev-parse", "HEAD"]), old);
    assert_eq!(fs::read(s.work.join("a")).unwrap(), b"main");
    fs::remove_file(lock).unwrap();
    c(&["merge", "--continue"]);
    assert_eq!(
        git(&["rev-parse", "HEAD^{tree}"]),
        git(&["rev-parse", "topic^{tree}"])
    );
    assert_eq!(git(&["rev-parse", "HEAD^1"]), old);
    let log = c(&["log", "--topo-order", "--oneline", "--path", "a"]);
    c(&["commit-graph", "write", "--reachable", "--changed-paths"]);
    assert_eq!(log, c(&["log", "--topo-order", "--oneline", "--path", "a"]));
    c(&["undo"]);
    assert_eq!(git(&["rev-parse", "HEAD"]), old);
    c(&["gc", "--apply"]);
    c(&["redo"]);
    assert_eq!(fs::read(s.work.join("a")).unwrap(), b"topic");
    c(&["check", "--full"]);
    git(&["fsck", "--strict"]);
}

#[test]
fn damaged_conflict_record_cannot_authorize_recovery_or_pruning() {
    for (args, marker) in [
        (&["merge", "--lines", "topic"][..], "merge-state"),
        (&["rebase", "topic"][..], "replay-state"),
    ] {
        let s = divergence();
        failure(s.cogit().args(args));
        let path = s.work.join(".cogit").join(marker);
        let mut data = fs::read(&path).unwrap();
        data[1] ^= 1;
        fs::write(&path, &data).unwrap();
        let state = || {
            (
                success(s.git().args(["rev-parse", "HEAD"])),
                fs::read(s.work.join(".cogit/index")).unwrap(),
                fs::read(s.work.join("a")).unwrap(),
            )
        };
        let before = state();
        for cmd in [
            [args[0], "--abort"],
            [args[0], "--continue"],
            ["gc", "--apply"],
            ["save", "oops"],
        ] {
            failure(s.cogit().args(cmd));
        }
        assert_eq!(before, state());
        assert_eq!(fs::read(path).unwrap(), data);
    }
}
