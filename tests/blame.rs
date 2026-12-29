mod common;

use common::{failure, success, success_with_input, Sandbox};
use std::ffi::OsStr;
use std::fs;

fn id(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap().trim().to_owned()
}

fn init() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    s
}

fn save(s: &Sandbox, message: &str) -> String {
    success(s.cogit().args(["add", "-A"]));
    success(s.cogit().args(["save", message]));
    id(success(s.cogit().args(["rev-parse", "HEAD"])))
}

fn commit(s: &Sandbox, tree: &str, parents: &[&str]) -> String {
    let mut cmd = s.cogit();
    cmd.args(["commit-tree", tree, "-m", "fixture"]);
    for p in parents {
        cmd.args(["-p", p]);
    }
    id(success(&mut cmd))
}

fn blob(s: &Sandbox, bytes: &[u8]) -> String {
    fs::write(s.work.join("input"), bytes).unwrap();
    id(success(s.cogit().args(["hash-object", "-w", "input"])))
}

fn tree(s: &Sandbox, name: &[u8], blob: &str) -> String {
    let mut record = format!("100644 blob {blob}\t").into_bytes();
    record.extend_from_slice(name);
    record.push(0);
    id(success_with_input(
        s.cogit().args(["mktree", "-z"]),
        &record,
    ))
}

#[derive(Debug, Eq, PartialEq)]
struct Attribution {
    commit: String,
    original: usize,
    final_line: usize,
    filename: String,
    content: String,
}

// Ignore Git's author/committer metadata and group boundaries. Keep quoted
// names verbatim and preserve CRs, tabs and whitespace in the text records.
fn records(bytes: Vec<u8>) -> Vec<Attribution> {
    let text = String::from_utf8(bytes).unwrap();
    let mut lines = text.split_terminator('\n');
    let mut out = Vec::new();
    while let Some(header) = lines.next() {
        let mut fields = header.split(' ');
        let commit = fields.next().unwrap().to_owned();
        assert_eq!(commit.len(), 40);
        let original = fields.next().unwrap().parse().unwrap();
        let final_line = fields.next().unwrap().parse().unwrap();
        let filename = lines
            .by_ref()
            .find_map(|l| l.strip_prefix("filename "))
            .unwrap()
            .to_owned();
        let content = lines.next().unwrap().strip_prefix('\t').unwrap().to_owned();
        out.push(Attribution {
            commit,
            original,
            final_line,
            filename,
            content,
        });
    }
    out
}

fn compare(s: &Sandbox, rev: &str, name: impl AsRef<OsStr>) -> Vec<Attribution> {
    let args = ["blame", "--line-porcelain", rev, "--"];
    let expected = records(success(
        s.git().arg("--no-optional-locks").args(args).arg(&name),
    ));
    let got = records(success(s.cogit().args(args).arg(&name)));
    assert_eq!(got, expected);
    got
}

#[test]
fn follows_edits_and_both_kinds_of_rename_without_reading_local_changes() {
    let s = init();
    fs::create_dir(s.work.join("src")).unwrap();
    fs::write(
        s.work.join("src/old"),
        b"alpha\r\ndelete\ncharlie\ndelta\nlast",
    )
    .unwrap();
    let root = save(&s, "root");
    success(s.cogit().args(["tag", "-a", "start", "-m", "first"]));
    fs::rename(s.work.join("src/old"), s.work.join("tmp")).unwrap();
    save(&s, "move");
    fs::rename(s.work.join("tmp"), s.work.join("new name")).unwrap();
    fs::write(
        s.work.join("new name"),
        b"alpha\r\ncharlie\ndelta\ninsert\nlast",
    )
    .unwrap();
    let edited = save(&s, "move and edit");
    fs::write(
        s.work.join("new name"),
        b"first\nalpha\r\ncharlie\ninsert\nlast",
    )
    .unwrap();
    let tip = save(&s, "insert and delete");
    fs::write(s.work.join("new name"), b"picked").unwrap();
    success(s.cogit().args(["add", "new name"]));
    fs::write(s.work.join("new name"), b"local").unwrap();
    let index = fs::read(s.work.join(".cogit/index")).unwrap();
    let expected = format!("{tip}\tnew name\t1\t1\tfirst\n{root}\tsrc/old\t1\t2\talpha\r\n{root}\tsrc/old\t3\t3\tcharlie\n{edited}\tnew name\t4\t4\tinsert\n{root}\tsrc/old\t5\t5\tlast");
    for args in [
        &["new name"][..],
        &["--", "new name"],
        &["main", "new name"],
        &["HEAD", "--", "new name"],
    ] {
        assert_eq!(
            success(s.cogit().arg("blame").args(args)),
            expected.as_bytes()
        );
    }
    compare(&s, "HEAD", "new name");
    compare(&s, &edited, "new name");
    compare(&s, "start", "src/old");
    assert_eq!(fs::read(s.work.join(".cogit/index")).unwrap(), index);
    assert_eq!(fs::read(s.work.join("new name")).unwrap(), b"local");
}

#[test]
fn merge_passes_disjoint_lines_to_both_parents_and_keeps_its_resolution() {
    let s = init();
    let make =
        |text: &[u8], parents: &[&str]| commit(&s, &tree(&s, b"file", &blob(&s, text)), parents);
    let root = make(b"top\nbase\nend\n", &[]);
    let left = make(b"top\nleft\nbase\nend\n", &[&root]);
    let right = make(b"top\nbase\nright\nend\n", &[&root]);
    let extra = make(b"top\nbase\nright\nend\n", &[&right]);
    let merge = make(b"top\nleft\nresolved\nright\nend\n", &[&left, &extra]);
    let result = compare(&s, &merge, "file");
    assert_eq!(
        result.iter().map(|l| &l.commit).collect::<Vec<_>>(),
        [&root, &left, &merge, &right, &root]
    );
    // The second parent supplies the entire file, including a line that
    // could otherwise have been attributed to an unrelated first parent.
    let other = make(b"top\nother\n", &[]);
    let same = make(b"top\nbase\nright\nend\n", &[&other, &extra]);
    assert_eq!(compare(&s, &same, "file")[0].commit, root);
}

#[test]
fn repeated_lines_allow_either_shortest_alignment_without_reusing_an_origin() {
    let s = init();
    fs::write(s.work.join("file"), b"a\nb\na\nb\n").unwrap();
    let root = save(&s, "root");
    fs::write(s.work.join("file"), b"b\na\nb\na\n").unwrap();
    let tip = save(&s, "rotate");
    let args = ["blame", "--line-porcelain", "HEAD", "--", "file"];
    for output in [success(s.cogit().args(args)), success(s.git().args(args))] {
        let result = records(output);
        assert_eq!(result.len(), 4);
        let mut passed = Vec::new();
        for (i, line) in result.iter().enumerate() {
            assert_eq!(line.filename, "file");
            assert_eq!(line.final_line, i + 1);
            assert_eq!(line.content, ["b", "a"][i % 2]);
            if line.commit == root {
                passed.push((line.original, line.final_line));
            } else {
                assert_eq!(line.commit, tip);
                assert_eq!(line.original, line.final_line);
            }
        }
        assert!(passed == [(1, 2), (2, 3), (3, 4)] || passed == [(2, 1), (3, 2), (4, 3)]);
    }
}

#[cfg(unix)]
#[test]
fn raw_paths_survive_option_parsing_rename_and_git_quoting() {
    use std::os::unix::ffi::OsStrExt;
    let s = init();
    let data = blob(&s, b"one\ntwo\n");
    let root = commit(&s, &tree(&s, b"old\t\xfe", &data), &[]);
    let name = b"-new\xff";
    let moved = commit(&s, &tree(&s, name, &data), &[&root]);
    success(
        s.cogit()
            .args(["update-ref", "HEAD", &moved, &"0".repeat(40)]),
    );
    let path = OsStr::from_bytes(name);
    assert_eq!(compare(&s, "HEAD", path)[0].filename, "\"old\\t\\376\"");
    let output = success(s.cogit().args(["blame", "--"]).arg(path));
    assert!(output.starts_with(format!("{root}\t\"old\\t\\376\"\t1\t1\tone\n").as_bytes()));
}

#[test]
fn empty_text_newline_edits_and_invalid_arguments() {
    let s = init();
    failure(s.cogit().args(["blame", "file"]));
    fs::write(s.work.join("file"), b"one\ntwo").unwrap();
    fs::write(s.work.join("empty"), b"").unwrap();
    fs::write(s.work.join("binary"), b"a\0b").unwrap();
    fs::write(s.work.join("invalid"), b"\xff").unwrap();
    save(&s, "root");
    fs::write(s.work.join("file"), b"one\ntwo\n").unwrap();
    let tip = save(&s, "newline");
    assert_eq!(compare(&s, "HEAD", "file")[1].commit, tip);
    assert!(success(s.cogit().args(["blame", "empty"])).is_empty());
    let not_commit = blob(&s, b"blob");
    for args in [
        &[][..],
        &["--"],
        &["binary"],
        &["invalid"],
        &["missing"],
        &["../file"],
        &["bad-ref", "file"],
        &[&not_commit, "file"],
        &["HEAD", "--", "file", "extra"],
    ] {
        failure(s.cogit().arg("blame").args(args));
    }
}

#[test]
fn broken_history_and_limits_never_emit_partial_attribution() {
    let s = init();
    let base = blob(&s, b"kept\n");
    let old_tree = tree(&s, b"file", &base);
    let root = commit(&s, &old_tree, &[]);
    let added = blob(&s, b"inserted\nkept\n");
    let next = commit(&s, &tree(&s, b"file", &added), &[&root]);
    let tip = commit(
        &s,
        &tree(&s, b"file", &blob(&s, b"first\ninserted\nkept\n")),
        &[&next],
    );
    for oid in [&base, &old_tree, &root] {
        let object = s
            .work
            .join(".cogit/objects")
            .join(&oid[..2])
            .join(&oid[2..]);
        let original = fs::read(&object).unwrap();
        fs::remove_file(&object).unwrap();
        failure(s.cogit().args(["blame", &tip, "file"]));
        fs::write(&object, b"corrupt").unwrap();
        failure(
            s.cogit()
                .args(["blame", "--line-porcelain", &tip, "--", "file"]),
        );
        fs::write(&object, original).unwrap();
    }
    let many = blob(&s, &vec![b'\n'; 200_001]);
    let large = commit(&s, &tree(&s, b"file", &many), &[&tip]);
    failure(s.cogit().args(["blame", &large, "file"]));
    let mut steps = 100;
    assert!(cogit::delta_diff::bounded_myers(&[0; 30], &[1; 30], &mut steps).is_none());
}

#[test]
fn merge_follows_a_different_filename_on_the_second_parent() {
    let s = init();
    let make = |name: &[u8], text: &[u8], parents: &[&str]| {
        commit(&s, &tree(&s, name, &blob(&s, text)), parents)
    };
    let root = make(b"old", b"top\nmiddle\nend\n", &[]);
    let left = make(b"new", b"top\nleft\nmiddle\nend\n", &[&root]);
    let right = make(b"old", b"top\nmiddle\nright\nend\n", &[&root]);
    let merge = make(b"new", b"top\nleft\nmiddle\nright\nend\n", &[&left, &right]);
    let got = compare(&s, &merge, "new");
    assert_eq!(got[1].commit, left);
    assert_eq!(got[3].commit, right);
    assert_eq!(got[3].filename, "old");
}

#[test]
fn too_many_similarity_pairs_is_an_error_but_exact_moves_still_work() {
    let s = init();
    let exact = blob(&s, b"exact\n");
    let make = |prefix: &str, content: &[u8], parents: &[&str]| {
        let data = blob(&s, content);
        let mut rows = format!("100644 blob {exact}\t{prefix}-exact\n");
        for n in 0..101 {
            rows.push_str(&format!("100644 blob {data}\t{prefix}-{n}\n"));
        }
        let tree = id(success_with_input(s.cogit().arg("mktree"), rows.as_bytes()));
        commit(&s, &tree, parents)
    };
    let root = make("old", b"one\ntwo\n", &[]);
    let tip = make("new", b"one\nthree\n", &[&root]);
    failure(s.cogit().args(["blame", &tip, "new-0"]));
    assert_eq!(
        success(s.cogit().args(["blame", &tip, "new-exact"])),
        format!("{root}\told-exact\t1\t1\texact\n").as_bytes()
    );
}
