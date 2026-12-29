mod common;

use cogit::graph::{self, CommitGraph};
use cogit::object::blob::Blob;
use cogit::object::commit::{Commit, Signature};
use cogit::object::tree::{Entry, Mode, Tree};
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use common::{failure, success, Sandbox};
use sha1::{Digest, Sha1};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

struct Fixture {
    s: Sandbox,
    repo: Repository,
}

impl Fixture {
    fn new() -> Self {
        let s = Sandbox::new();
        let (repo, _) = Repository::init(&s.work).unwrap();
        Self { s, repo }
    }

    fn graph(&self) -> PathBuf {
        self.repo.git_dir().join("objects/info/commit-graph")
    }

    fn tree(&self, items: &[(&str, Mode, ObjectId)]) -> ObjectId {
        let entries = items
            .iter()
            .map(|&(name, mode, id)| Entry {
                name: name.as_bytes().to_vec(),
                mode,
                id,
            })
            .collect();
        self.repo
            .objects()
            .write(&Object::Tree(Tree::new(entries).unwrap()))
            .unwrap()
    }

    fn blob(&self, data: &str) -> ObjectId {
        self.repo
            .objects()
            .write_blob(&Blob::new(data.as_bytes().to_vec()))
            .unwrap()
    }

    fn save(&self, tree: ObjectId, parents: &[ObjectId], subject: &str) -> ObjectId {
        let signature = Signature::new("Test", "a@example.com", "946782245 +0000").unwrap();
        let c = Commit::new(
            tree,
            parents.to_vec(),
            signature.clone(),
            signature,
            format!("{subject}\n").into_bytes(),
        )
        .unwrap();
        self.repo.objects().write(&Object::Commit(c)).unwrap()
    }

    fn tip(&self, id: ObjectId) {
        let before = self.repo.resolve_ref("HEAD").unwrap().id;
        self.repo.update_ref("HEAD", id, before).unwrap();
    }

    fn log(&self, path: &str) -> Vec<u8> {
        success(self.s.cogit().args(["log", "--oneline", "--", path]))
    }

    fn write(&self) {
        success(
            self.s
                .cogit()
                .args(["commit-graph", "write", "--reachable", "--changed-paths"]),
        );
        success(self.s.git().args(["commit-graph", "verify"]));
        success(self.s.cogit().args(["commit-graph", "verify"]));
    }

    fn native(&self) {
        fs::remove_file(self.graph()).unwrap();
        success(
            self.s
                .git()
                .args(["commit-graph", "write", "--reachable", "--changed-paths"]),
        );
        success(self.s.cogit().args(["commit-graph", "verify"]));
    }
}

#[test]
fn unequal_lanes_octopus_and_generation_pruning_match_full_reachability() {
    let f = Fixture::new();
    let empty = f.tree(&[]);
    let tree = f.tree(&[("file", Mode::File, f.blob("hello"))]);
    let root = f.save(empty, &[], "root");
    let a = f.save(empty, &[root], "a");
    let b = f.save(tree, &[a], "b");
    let c = f.save(empty, &[root], "c");
    let tip = f.save(tree, &[root, b, c], "merge");
    f.tip(tip);
    let ids = [root, a, b, c, tip];
    assert_eq!(
        success(f.s.cogit().args(["log", "--oneline"])),
        format!("{tip} merge\n{root} root\n{b} b\n{c} c\n{a} a\n").as_bytes()
    );
    let topo = String::from_utf8(success(f.s.cogit().args([
        "log",
        "--topo-order",
        "--oneline",
    ])))
    .unwrap();
    assert_eq!(
        topo,
        format!("{tip} merge\n{b} b\n{c} c\n{a} a\n{root} root\n")
    );
    // Git may order independent siblings differently; compare every edge.
    let native = success(
        f.s.git()
            .args(["rev-list", "--topo-order", "--parents", "HEAD"]),
    );
    let position = |id: &str| topo.lines().position(|line| line.starts_with(id)).unwrap();
    for line in std::str::from_utf8(&native).unwrap().lines() {
        let mut ids = line.split_whitespace();
        let child = position(ids.next().unwrap());
        assert!(ids.all(|parent| child < position(parent)));
    }
    assert_eq!(f.log("file"), format!("{tip} merge\n{b} b\n").as_bytes());
    let full = CommitGraph::default();
    assert!(graph::is_ancestor(&f.repo, root, tip).unwrap());
    f.write();
    for native in [false, true] {
        if native {
            f.native();
        }
        let index = CommitGraph::read(&f.repo).unwrap();
        assert_eq!(index.generation(root), Some(1));
        assert_eq!(index.generation(tip), Some(4));
        assert_eq!(f.log("file"), format!("{tip} merge\n{b} b\n").as_bytes());
        for x in ids {
            for y in ids {
                let expected = full.ancestry(&f.repo, x, y).unwrap();
                let actual = index.ancestry(&f.repo, x, y).unwrap();
                assert_eq!(actual.found, expected.found);
                assert!(actual.visited <= expected.visited);
            }
        }
        let result = index.ancestry(&f.repo, c, b).unwrap();
        assert_eq!((result.visited, result.pruned), (2, 1));
    }
}

#[test]
fn first_parent_filters_include_prefixes_deletes_modes_and_replacements() {
    let f = Fixture::new();
    let data = f.blob("x");
    let nested = |mode| {
        let leaf = f.tree(&[("x", mode, data)]);
        let dir = f.tree(&[("sub", Mode::Directory, leaf)]);
        f.tree(&[("src", Mode::Directory, dir)])
    };
    let trees = [
        nested(Mode::File),
        nested(Mode::Executable),
        f.tree(&[("src", Mode::File, data)]),
        f.tree(&[]),
        f.tree(&[]),
        f.tree(&[("é", Mode::File, data)]),
    ];
    let mut parents = Vec::new();
    for (i, tree) in trees.into_iter().enumerate() {
        parents = vec![f.save(tree, &parents, &i.to_string())];
    }
    f.tip(parents[0]);
    let paths = ["src", "src/sub", "src/sub/x", "src2", "é"];
    let baseline = paths.map(|p| f.log(p));
    for (p, expected) in paths.iter().zip(&baseline) {
        assert_eq!(
            *expected,
            success(f.s.git().args(["log", "--format=%H %s", "--", p]))
        );
    }
    f.write();
    for native in [false, true] {
        if native {
            f.native();
        }
        for (p, expected) in paths.iter().zip(&baseline) {
            assert_eq!(f.log(p), *expected);
            assert_eq!(
                success(f.s.git().args(["log", "--format=%H %s", "--", p])),
                *expected
            );
        }
        assert_eq!(
            success(
                f.s.cogit()
                    .args(["log", "--topo-order", "--oneline", "--path", "src/sub/"])
            ),
            baseline[1]
        );
    }
    failure(f.s.cogit().args(["log", "--", "../src"]));
    failure(f.s.cogit().args(["log", "--graph", "--path", "src"]));
}

#[test]
fn actual_false_positive_is_checked_and_new_commits_are_not_filtered_out() {
    let f = Fixture::new();
    let tree = f.tree(&[("file", Mode::File, f.blob("one"))]);
    let root = f.save(tree, &[], "root");
    f.tip(root);
    f.write();
    let graph = CommitGraph::read(&f.repo).unwrap();
    let collision = (0..10000)
        .map(|i| format!("missing-{i}"))
        .find(|p| graph.might_change(root, p.as_bytes()))
        .unwrap();
    assert!(f.log(&collision).is_empty());
    assert!(!graph.might_change(root, b"absent"));
    let tree = f.tree(&[("absent", Mode::File, f.blob("two"))]);
    let tip = f.save(tree, &[root], "new");
    f.tip(tip);
    assert!(graph.might_change(tip, b"absent"));
    assert_eq!(graph.generation(tip), None);
    assert!(graph::is_ancestor(&f.repo, root, tip).unwrap());
    let expected = format!("{tip} new\n");
    assert_eq!(f.log("absent"), expected.as_bytes());
    assert_eq!(
        f.log("file"),
        format!("{tip} new\n{root} root\n").as_bytes()
    );
    success(f.s.cogit().args(["commit-graph", "write"]));
    success(f.s.git().args(["commit-graph", "verify"]));
    assert!(CommitGraph::read(&f.repo)
        .unwrap()
        .might_change(root, b"absent"));
    assert_eq!(f.log("absent"), expected.as_bytes());
    fs::remove_file(f.graph()).unwrap();
    assert_eq!(f.log("absent"), expected.as_bytes());
}

fn chunk(bytes: &[u8], name: &[u8]) -> usize {
    let entry = bytes[8..]
        .as_chunks::<12>()
        .0
        .iter()
        .find(|entry| &entry[..4] == name)
        .unwrap();
    u64::from_be_bytes(entry[4..].try_into().unwrap()) as usize
}

#[test]
fn corruption_including_rechecksummed_false_negative_falls_back_without_hiding_missing_commits() {
    let f = Fixture::new();
    failure(f.s.cogit().args(["commit-graph", "write"]));
    let tree = f.tree(&[("file", Mode::File, f.blob("one"))]);
    let root = f.save(tree, &[], "root");
    let tip = f.save(tree, &[root], "no changes");
    f.tip(tip);
    let baseline = f.log("file");
    f.write();
    let original = fs::read(f.graph()).unwrap();
    let end = original.len() - 20;
    let lock = f.graph().with_extension("lock");
    fs::write(&lock, "busy").unwrap();
    failure(f.s.cogit().args(["commit-graph", "write"]));
    assert_eq!(fs::read(&lock).unwrap(), b"busy");
    assert_eq!(fs::read(f.graph()).unwrap(), original);
    fs::remove_file(lock).unwrap();
    for offset in [
        0,
        12,
        chunk(&original, b"OIDF"),
        chunk(&original, b"OIDL"),
        chunk(&original, b"CDAT") + 20,
        chunk(&original, b"CDAT") + 28,
        chunk(&original, b"BIDX"),
        chunk(&original, b"BDAT") + 12,
        end,
    ] {
        let mut damaged = original.clone();
        if offset == 0 {
            damaged.truncate(9);
        } else if offset == end {
            damaged[end] ^= 1;
        } else {
            if offset == chunk(&original, b"BDAT") + 12 {
                damaged[offset..end].fill(0);
            } else {
                damaged[offset] ^= 0x40;
            }
            let digest = Sha1::digest(&damaged[..end]);
            damaged[end..].copy_from_slice(&digest);
        }
        fs::write(f.graph(), damaged).unwrap();
        failure(f.s.cogit().args(["commit-graph", "verify"]));
        assert_eq!(f.log("file"), baseline);
        assert!(graph::is_ancestor(&f.repo, root, tip).unwrap());
    }
    fs::write(f.graph(), original).unwrap();
    let id = root.to_string();
    fs::remove_file(
        f.repo
            .git_dir()
            .join("objects")
            .join(&id[..2])
            .join(&id[2..]),
    )
    .unwrap();
    failure(f.s.cogit().args(["log", "--path", "missing"]));
    failure(f.s.cogit().args(["commit-graph", "verify"]));
}

#[test]
fn saturated_filter_and_timestamp_boundary_do_not_truncate_history() {
    let f = Fixture::new();
    let data = f.blob("all the same");
    let names: Vec<_> = (0..513).map(|i| format!("f{i}")).collect();
    let files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), Mode::File, data))
        .collect();
    let tree = f.tree(&files);
    let dated = |seconds: u64| {
        let sig = Signature::new("Test", "a@example.com", &format!("{seconds} +0000")).unwrap();
        let c = Commit::new(tree, vec![], sig.clone(), sig, b"large\n".to_vec()).unwrap();
        f.repo.objects().write(&Object::Commit(c)).unwrap()
    };
    let root = dated((1 << 34) - 1);
    f.tip(root);
    f.write();
    fs::remove_file(f.repo.git_dir().join("commit-graph.checksum")).unwrap();
    let graph = CommitGraph::read(&f.repo).unwrap();
    assert!(graph.might_change(root, b"f513"));
    assert_eq!(f.log("f512"), format!("{root} large\n").as_bytes());
    assert!(f.log("f513").is_empty());
    let previous = fs::read(f.graph()).unwrap();
    let too_late = dated(1 << 34);
    f.tip(too_late);
    failure(f.s.cogit().args(["commit-graph", "write"]));
    assert_eq!(fs::read(f.graph()).unwrap(), previous);
    assert_eq!(f.log("f0"), format!("{too_late} large\n").as_bytes());
    assert!(graph::is_ancestor(&f.repo, tree, root).is_err());
}

#[test]
#[ignore = "local cost experiment; run with --release --ignored --nocapture"]
fn measure() {
    fn median(mut run: impl FnMut()) -> u128 {
        run();
        let mut samples = [0; 9];
        for elapsed in &mut samples {
            let start = Instant::now();
            run();
            *elapsed = start.elapsed().as_micros();
        }
        samples.sort();
        samples[4]
    }
    let f = Fixture::new();
    let mut ids = Vec::new();
    for i in 0..400 {
        let leaf = f.tree(&[("file", Mode::File, f.blob(&(i / 40).to_string()))]);
        let tree = f.tree(&[
            ("lib", Mode::Directory, leaf),
            ("noise", Mode::File, f.blob(&i.to_string())),
        ]);
        ids.push(f.save(tree, &ids[ids.len().saturating_sub(1)..], "change"));
    }
    f.tip(ids[399]);
    let expected = f.log("lib/file");
    let query = || assert_eq!(f.log("lib/file"), expected);
    let ancestry = || assert!(!graph::is_ancestor(&f.repo, ids[399], ids[398]).unwrap());
    let full_time = median(query);
    let full_ancestry = median(ancestry);
    let full = CommitGraph::default()
        .ancestry(&f.repo, ids[399], ids[398])
        .unwrap();
    let start = Instant::now();
    CommitGraph::write(&f.repo, true).unwrap();
    let write = start.elapsed().as_micros();
    let indexed_time = median(query);
    let indexed_ancestry = median(ancestry);
    let index = CommitGraph::read(&f.repo).unwrap();
    let fast = index.ancestry(&f.repo, ids[399], ids[398]).unwrap();
    let checks = ids
        .iter()
        .filter(|&&id| index.might_change(id, b"lib/file"))
        .count();
    let bytes = fs::metadata(f.graph()).unwrap().len();
    println!("400 commits; build {write} us; graph {bytes} bytes; path: {} matches, 400 -> {checks} checks, {full_time} -> {indexed_time} us; ancestry: {} -> {} visits, {full_ancestry} -> {indexed_ancestry} us", expected.iter().filter(|&&b| b == b'\n').count(), full.visited, fast.visited);
}
