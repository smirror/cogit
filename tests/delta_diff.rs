mod common;

use cogit::delta_diff::{edits, lines, renames, Algorithm, Edit};
use cogit::index::{Snapshot, Tracked};
use cogit::object::{blob::Blob, tree::Mode};
use common::{failure, success, Sandbox};
use std::fs;

// Independent insert/delete DP oracle. A replacement costs two steps.
fn distance(a: &[u8], b: &[u8]) -> usize {
    let mut row: Vec<_> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = if x == y {
                diagonal
            } else {
                1 + row[j].min(row[j + 1])
            };
            diagonal = row[j + 1];
            row[j + 1] = cost;
        }
    }
    row[b.len()]
}

fn check(a: &[u8], b: &[u8], algorithm: Algorithm) -> usize {
    let script = edits(a, b, algorithm);
    let (mut x, mut y, mut cost) = (0, 0, 0);
    let mut rebuilt = Vec::new();
    for (i, e) in script.iter().enumerate() {
        assert!(!e.old.is_empty() || !e.new.is_empty());
        assert!(i == 0 || x < e.old.start);
        assert_eq!(&a[x..e.old.start], &b[y..e.new.start]);
        rebuilt.extend_from_slice(&a[x..e.old.start]);
        rebuilt.extend_from_slice(&b[e.new.clone()]);
        cost += e.old.len() + e.new.len();
        x = e.old.end;
        y = e.new.end;
    }
    rebuilt.extend_from_slice(&a[x..]);
    assert_eq!(rebuilt, b, "{a:?} -> {b:?}: {script:?}");
    cost
}

#[test]
fn exhaustive_short_scripts_replay_and_myers_is_shortest() {
    let words: Vec<Vec<_>> = (1u32..256)
        .map(|word| (0..word.ilog2()).map(|i| ((word >> i) & 1) as u8).collect())
        .collect();
    for a in &words {
        for b in &words {
            assert_eq!(
                check(a, b, Algorithm::Myers),
                distance(a, b),
                "{a:?} -> {b:?}"
            );
            check(a, b, Algorithm::Patience);
        }
    }
}

#[test]
fn skewed_inputs_and_sparse_changes_keep_base_coordinates() {
    let long = vec![b'a'; 10_000];
    for (a, b) in [(&long[..], &b"b"[..]), (b"b", &long)] {
        assert_eq!(check(a, b, Algorithm::Myers), 10_001);
    }
    let mut side = long.clone();
    side[7] = b'X';
    side[9990] = b'Y';
    assert_eq!(check(&long, &side, Algorithm::Myers), 4);
    assert_eq!(
        edits(
            &lines(b"first\nsecond\n"),
            &lines(b"first\nnext\nsecond\n"),
            Algorithm::Myers
        ),
        vec![Edit {
            old: 1..1,
            new: 1..2
        }]
    );
}

#[test]
fn patience_prefers_unique_anchors_and_falls_back_without_them() {
    let (a, b) = (b"xaa", b"aax");
    assert_eq!(check(a, b, Algorithm::Myers), 2);
    assert_eq!(check(a, b, Algorithm::Patience), 4);
    // The final pile tops D,B,C are not a chain. Trace back to A,B,C.
    assert_eq!(
        edits(b"ABCD", b"DABC", Algorithm::Patience),
        [
            Edit {
                old: 0..0,
                new: 0..1
            },
            Edit {
                old: 3..4,
                new: 4..4
            }
        ]
    );
    let (a, b) = (b"ababab", b"bababa");
    assert_eq!(
        edits(a, b, Algorithm::Patience),
        edits(a, b, Algorithm::Myers)
    );
}

fn saved(files: &[(&str, &[u8])]) -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    for (path, bytes) in files {
        fs::write(s.work.join(path), bytes).unwrap();
    }
    success(s.cogit().args(["track", "-A"]));
    success(s.cogit().args(["save", "base"]));
    s
}

// The review format deliberately omits blob ID lines. Compare all other
// bytes, including the real hunk ranges, path quoting and newline markers.
fn oracle(s: &Sandbox, args: &[&str]) -> Vec<u8> {
    let git = success(
        s.git()
            .args(["--no-optional-locks", "diff"])
            .args(args)
            .args(["--no-color", "--no-indent-heuristic"]),
    );
    let expected: Vec<_> = git
        .split_inclusive(|&b| b == b'\n')
        .filter(|line| !line.starts_with(b"index "))
        .flatten()
        .copied()
        .collect();
    let got = success(s.cogit().arg("diff").args(args));
    assert_eq!(got, expected);
    got
}

#[test]
fn cli_selects_different_scripts_for_a_unique_anchor() {
    let s = saved(&[("file", b"x\na\na\n")]);
    fs::write(s.work.join("file"), b"a\na\nx\n").unwrap();
    let shortest = oracle(&s, &["--diff-algorithm=myers"]);
    let anchored = oracle(&s, &["--diff-algorithm=patience"]);
    assert_ne!(shortest, anchored);
    assert_eq!(success(s.cogit().arg("diff")), shortest);
    assert_eq!(
        success(s.cogit().args(["diff", "--algorithm", "patience", "HEAD"])),
        anchored
    );
}

#[test]
fn git_agrees_on_touching_and_separate_hunks_and_final_lf() {
    let s = saved(&[
        ("a", b"0\n1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15"),
        ("b", b"cr\r\nend"),
        ("c", b"a\nb\n"),
    ]);
    fs::write(
        s.work.join("a"),
        b"zero\nextra\n1\n2\n3\n4\n5\n6\nseven\n8\n9\n10\n11\n12\n13\n14\nlast",
    )
    .unwrap();
    fs::write(s.work.join("b"), b"new\r\nend").unwrap();
    fs::write(s.work.join("c"), b"a\nb").unwrap();
    for algorithm in ["myers", "patience"] {
        oracle(&s, &["--diff-algorithm", algorithm]);
    }
}

#[test]
fn git_agrees_on_empty_ranges_singletons_and_quoted_paths() {
    let s = saved(&[
        ("gone", b"gone"),
        ("was-empty", b""),
        ("now-empty", b"old\n"),
    ]);
    fs::remove_file(s.work.join("gone")).unwrap();
    fs::write(s.work.join("was-empty"), b"line\n").unwrap();
    fs::write(s.work.join("now-empty"), b"").unwrap();
    fs::write(s.work.join("new\tfile"), b"one\ntwo\n").unwrap();
    fs::write(s.work.join("two words"), b"line\n").unwrap();
    success(s.cogit().args(["add", "-A"]));
    oracle(&s, &["--cached"]);
}

#[test]
fn cached_exact_and_edited_moves_match_git_and_ignore_later_edits() {
    let s = saved(&[("old", b"1\n2\n3\n4\n"), ("raw", b"\0\xff")]);
    fs::rename(s.work.join("old"), s.work.join("moved")).unwrap();
    fs::rename(s.work.join("raw"), s.work.join("other")).unwrap();
    fs::write(s.work.join("moved"), b"1\n2\n3\n5\n").unwrap();
    success(s.cogit().args(["add", "-A"]));
    fs::write(s.work.join("moved"), b"unpicked\n").unwrap();
    assert_eq!(
        oracle(&s, &["--cached", "--name-status", "-M"]),
        b"R075\told\tmoved\nR100\traw\tother\n"
    );
    oracle(&s, &["--cached", "--find-renames"]);
    assert_eq!(
        success(s.cogit().args(["diff", "--cached", "--name-status"])),
        b"A\tmoved\nD\told\nA\tother\nD\traw\n"
    );
    assert_eq!(
        success(s.cogit().args(["diff", "-M", "--name-status"])),
        b"M\tmoved\n"
    );
}

#[test]
fn worktree_moves_need_tracking_respect_threshold_and_reject_binary_similarity() {
    let s = saved(&[
        ("a", b"a\nb\n"),
        ("b", b"\0\nsame\nsame\n"),
        ("c", b"q\nold\n"),
        ("d", b"\xff"),
    ]);
    for (old, new, bytes) in [
        ("a", "x", &b"a\nc\n"[..]),
        ("b", "y", b"\0\nsame\nsame\nmore\n"),
        ("c", "z", b"q\nnew\n"),
    ] {
        fs::remove_file(s.work.join(old)).unwrap();
        fs::write(s.work.join(new), bytes).unwrap();
    }
    fs::write(s.work.join("d"), b"valid").unwrap();
    let summary = || success(s.cogit().args(["diff", "--renames", "--name-status"]));
    assert_eq!(summary(), b"D\ta\nD\tb\nD\tc\nM\td\n");
    success(s.cogit().args(["track", "-A"]));
    assert_eq!(summary(), b"D\tb\nD\tc\nM\td\nR050\ta\tx\nA\ty\nA\tz\n");
    let patch = String::from_utf8(success(s.cogit().args(["diff", "HEAD", "-M"]))).unwrap();
    assert!(patch.contains("rename from a\nrename to x\n--- a/a\n+++ b/x\n"));
    assert_eq!(patch.matches("Binary files differ:").count(), 3);
    assert!(!patch.contains('\0'));
}

#[test]
fn ambiguous_exact_and_similar_moves_are_not_arbitrarily_paired() {
    let s = saved(&[
        ("a", b"same\n"),
        ("b", b"same\n"),
        ("c", b"1\n2\n3\n"),
        ("d", b"x\ny\na\n"),
        ("e", b"x\ny\nb\n"),
    ]);
    for path in ["a", "b", "c", "d", "e"] {
        fs::remove_file(s.work.join(path)).unwrap();
    }
    for (name, text) in [
        ("f", "same\n"),
        ("g", "1\n2\n4\n"),
        ("h", "1\n2\n5\n"),
        ("i", "x\ny\nc\n"),
    ] {
        fs::write(s.work.join(name), text).unwrap();
    }
    success(s.cogit().args(["track", "-A"]));
    let plain = success(s.cogit().args(["diff", "--name-status"]));
    assert_eq!(
        plain,
        b"D\ta\nD\tb\nD\tc\nD\td\nD\te\nA\tf\nA\tg\nA\th\nA\ti\n"
    );
    assert_eq!(
        success(s.cogit().args(["diff", "--name-status", "-M"])),
        plain
    );
}

#[test]
fn invalid_options_and_missing_blob_fail_without_partial_patch() {
    let s = saved(&[("a", b"first"), ("z", b"second")]);
    failure(s.cogit().args(["diff", "--algorithm", "unknown"]));
    failure(s.cogit().args(["diff", "--cached", "HEAD"]));
    failure(s.cogit().args(["diff", "unknown"]));
    let index = fs::read(s.work.join(".cogit/index")).unwrap();
    fs::write(s.work.join("a"), b"modified").unwrap();
    fs::write(s.work.join("z"), b"different").unwrap();
    let id = Blob::new(b"second".to_vec()).object_id().to_string();
    fs::remove_file(s.work.join(".cogit/objects").join(&id[..2]).join(&id[2..])).unwrap();
    failure(s.cogit().args(["diff", "-M"]));
    assert_eq!(fs::read(s.work.join(".cogit/index")).unwrap(), index);
    assert_eq!(fs::read(s.work.join("a")).unwrap(), b"modified");
}

#[test]
fn myers_cost_agrees_with_git_no_index_when_several_paths_are_shortest() {
    let s = Sandbox::new();
    for (left, right) in [
        ("ABCABBA", "CBABAC"),
        ("abababab", "babababa"),
        ("abcde", "edcba"),
    ] {
        let text = |s: &str| s.chars().map(|c| format!("{c}\n")).collect::<String>();
        fs::write(s.work.join("left"), text(left)).unwrap();
        fs::write(s.work.join("right"), text(right)).unwrap();
        let native = s
            .git_raw()
            .args([
                "diff",
                "--no-index",
                "--minimal",
                "--numstat",
                "left",
                "right",
            ])
            .output()
            .unwrap();
        assert_eq!(native.status.code(), Some(1)); // the files differ
        let stats = String::from_utf8(native.stdout).unwrap();
        let cost: usize = stats
            .split('\t')
            .take(2)
            .map(|n| n.parse::<usize>().unwrap())
            .sum();
        assert_eq!(
            check(left.as_bytes(), right.as_bytes(), Algorithm::Myers),
            cost
        );
    }
}

#[test]
fn mode_only_and_empty_file_moves_have_no_hunks() {
    use std::os::unix::fs::PermissionsExt;
    let s = saved(&[("file", b"run\n"), ("empty", b"")]);
    fs::set_permissions(s.work.join("file"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(s.work.join("empty"), s.work.join("renamed")).unwrap();
    success(s.cogit().args(["add", "-A"]));
    let patch = String::from_utf8(oracle(&s, &["--cached", "-M"])).unwrap();
    assert!(patch.contains("old mode 100644\nnew mode 100755\n"));
    assert!(patch.contains("rename from empty\nrename to renamed\n"));
    assert!(!patch.contains("@@"));
}

fn record(bytes: &[u8]) -> Tracked {
    Tracked {
        id: Blob::new(bytes.to_vec()).object_id(),
        mode: Mode::File,
        intent: false,
    }
}

#[test]
fn rename_loader_reads_each_inexact_path_once_and_propagates_errors() {
    let old = Snapshot::from([
        (b"a".to_vec(), record(b"a\na\na\n")),
        (b"b".to_vec(), record(b"b\nb\nb\n")),
        (b"c".to_vec(), record(b"c")),
    ]);
    let new = Snapshot::from([
        (b"x".to_vec(), record(b"a\nx\ny\n")),
        (b"y".to_vec(), record(b"b\nb\ny\n")),
        (b"z".to_vec(), record(b"c")),
    ]);
    let mut read = vec![];
    let found = renames(&old, &new, |path, _| {
        read.push(path[0]);
        Ok(Blob::new(
            match path {
                b"a" => b"a\na\na\n",
                b"b" => b"b\nb\nb\n",
                b"x" => b"a\nx\ny\n",
                b"y" => b"b\nb\ny\n",
                _ => panic!("exact candidates need no reads"),
            }
            .to_vec(),
        ))
    })
    .unwrap();
    read.sort();
    assert_eq!(read, b"abxy");
    assert_eq!(found.len(), 2); // do not count the single shared 'a' three times
    assert!(found
        .iter()
        .any(|r| r.from == b"b" && r.to == b"y" && r.percent == 66));
    assert!(renames(&old, &new, |_, _| Err(std::io::Error::other("unreadable"))).is_err());
}

#[test]
fn exact_pass_survives_the_inexact_pair_limit() {
    let mut old = Snapshot::from([(b"source".to_vec(), record(b"identical"))]);
    let mut new = Snapshot::from([(b"target".to_vec(), record(b"identical"))]);
    for i in 0..101 {
        old.insert(format!("old{i}").into_bytes(), record(b"old"));
        new.insert(format!("new{i}").into_bytes(), record(b"new"));
    }
    let moves = renames(&old, &new, |_, _| panic!("over budget")).unwrap();
    assert_eq!(moves.len(), 1);
    assert_eq!(moves[0].percent, 100);
}
