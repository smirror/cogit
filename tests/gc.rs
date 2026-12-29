mod common;

use cogit::object::{blob::Blob, ObjectId};
use cogit::repository::Repository;
use cogit::{gc, pack};
use common::{failure, success, success_with_input, Sandbox};
use rustix::fs::{flock, FlockOperation};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

fn fixture() -> (Sandbox, Repository) {
    let s = Sandbox::new();
    let (repo, _) = Repository::init(&s.work).unwrap();
    (s, repo)
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap().trim().to_owned()
}

fn store(repo: &Repository, data: &[u8]) -> ObjectId {
    repo.objects()
        .write_blob(&Blob::new(data.to_vec()))
        .unwrap()
}

fn loose(repo: &Repository, id: ObjectId) -> PathBuf {
    let s = id.to_string();
    repo.git_dir()
        .join(format!("objects/{}/{}", &s[..2], &s[2..]))
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for item in fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            let path = item.path();
            if item.file_type().unwrap().is_dir() {
                dirs.push(path);
            } else {
                out.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(path).unwrap(),
                );
            }
        }
    }
    out
}

fn no_change(s: &Sandbox, repo: &Repository) {
    let before = files(repo.git_dir());
    failure(s.cogit().arg("gc"));
    failure(s.cogit().args(["gc", "--apply"]));
    assert_eq!(files(repo.git_dir()), before);
}

#[test]
fn pack_only_and_loose_garbage_but_not_a_shelf_or_redo_are_reclaimed() {
    let (s, repo) = fixture();
    let file = s.work.join("file");
    fs::write(&file, b"base\n").unwrap();
    success(s.cogit().args(["track", "file"]));
    success(s.cogit().args(["save", "base"]));
    fs::write(&file, b"private shelf\n").unwrap();
    let shelf = text(success(s.cogit().args(["hash-object", "file"])));
    success(s.cogit().arg("shelve"));
    fs::write(&file, b"redo only\n").unwrap();
    success(s.cogit().args(["pick", "file"]));
    success(s.cogit().arg("undo"));
    fs::write(&file, b"base\n").unwrap();
    let all = pack::loose_ids(&repo).unwrap();
    let retained: Vec<_> = all
        .iter()
        .map(|id| (*id, repo.objects().read_raw(id).unwrap()))
        .collect();
    let data: Vec<_> = (0u32..2048)
        .flat_map(|n| Sha1::digest(n.to_be_bytes()))
        .collect();
    let dead = store(&repo, &data);
    success(s.cogit().arg("pack"));
    for id in pack::loose_ids(&repo).unwrap() {
        fs::remove_file(loose(&repo, id)).unwrap();
    }
    let extra = store(&repo, b"also unreferenced");
    let git = text(success(s.git().args(["fsck", "--unreachable"])));
    assert!(git.contains(&shelf));
    let before = files(repo.git_dir());
    let preview = text(success(s.cogit().arg("gc")));
    assert!(
        preview.contains("preview")
            && preview.contains(&dead.to_string())
            && preview.contains(&extra.to_string())
            && !preview.contains(&shelf)
    );
    assert_eq!(before, files(repo.git_dir()));
    println!(
        "git fsck before:\n{git}\n{preview}\n{}",
        text(success(s.git().args(["count-objects", "-v"])))
    );
    let report = text(success(s.cogit().args(["gc", "--apply"])));
    let after = files(repo.git_dir());
    let size = |f: &BTreeMap<PathBuf, Vec<u8>>| {
        f.iter()
            .filter(|(p, _)| p.starts_with("objects"))
            .map(|(_, v)| v.len())
            .sum::<usize>()
    };
    assert!(size(&before) > size(&after));
    assert!(report.contains(&format!("{} object bytes retained", size(&after))));
    assert!(report.contains(&format!("{} bytes reclaimed", size(&before) - size(&after))));
    for (p, v) in before.iter().filter(|(p, _)| !p.starts_with("objects")) {
        assert_eq!(&after[p], v);
    }
    assert_eq!(fs::read(&file).unwrap(), b"base\n");
    assert_eq!(pack::packed_ids(&repo).unwrap(), all);
    assert!(pack::loose_ids(&repo).unwrap().is_empty());
    for (id, raw) in retained {
        assert_eq!(repo.objects().read_raw(&id).unwrap(), raw);
    }
    for id in [dead, extra] {
        failure(s.git().args(["cat-file", "-p", &id.to_string()]));
    }
    success(s.git().args(["fsck", "--strict"]));
    let git = text(success(s.git().args(["fsck", "--unreachable"])));
    assert!(git.contains(&shelf));
    println!(
        "{report}\n{}\ngit fsck after:\n{git}",
        text(success(s.git().args(["count-objects", "-v"])))
    );
    success(s.cogit().arg("redo"));
    assert_eq!(success(s.git().args(["show", ":file"])), b"redo only\n");
    success(s.cogit().arg("undo"));
    success(s.cogit().arg("unshelve"));
    assert_eq!(fs::read(&file).unwrap(), b"private shelf\n");
    success(s.cogit().args(["gc", "--apply"]));
    success(s.cogit().arg("undo"));
    assert_eq!(fs::read(&file).unwrap(), b"base\n");
    success(s.cogit().arg("redo"));
    assert_eq!(fs::read(&file).unwrap(), b"private shelf\n");
}

#[test]
fn packed_shadows_annotated_tags_old_reflog_index_and_dangling_commits_survive() {
    let (s, repo) = fixture();
    let hidden = store(&repo, b"shadowed");
    let tip = store(&repo, b"loose");
    let tag = store(&repo, b"annotated");
    let logged = store(&repo, b"old reflog");
    let indexed = store(&repo, b"index");
    let committed = store(&repo, b"commit only");
    let tree = text(success_with_input(
        s.git().arg("mktree"),
        format!("100644 blob {committed}\ta\n").as_bytes(),
    ));
    success(s.git().args(["commit-tree", &tree, "-m", "no ref"]));
    success(
        s.git()
            .args(["tag", "-a", "annotated", "-m", "lab", &tag.to_string()]),
    );
    success(s.git().args(["tag", "shadow", &hidden.to_string()]));
    success(s.git().args(["pack-refs", "--all"]));
    fs::write(repo.git_dir().join("refs/tags/shadow"), format!("{tip}\n")).unwrap();
    fs::create_dir_all(repo.git_dir().join("logs/refs/tags")).unwrap();
    fs::write(
        repo.git_dir().join("logs/refs/tags/gone"),
        format!(
            "{logged} {} Demo <demo@example.com> 1 +0000\tdeleted\n",
            "0".repeat(40)
        ),
    )
    .unwrap();
    success(s.git().args([
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("100644,{indexed},new"),
    ]));
    success(s.cogit().arg("write-tree"));
    let keep = pack::loose_ids(&repo).unwrap();
    store(&repo, b"dead");
    success(s.cogit().args(["gc", "--apply"]));
    assert_eq!(pack::packed_ids(&repo).unwrap(), keep);
    assert_eq!(
        success(s.git().args(["cat-file", "-p", "annotated^{}"])),
        b"annotated"
    );
    assert_eq!(success(s.git().args(["show", ":new"])), b"index");
    fs::remove_file(repo.git_dir().join("refs/tags/shadow")).unwrap();
    assert_eq!(
        success(s.git().args(["cat-file", "-p", "shadow"])),
        b"shadowed"
    );
}

#[test]
fn no_collection_around_writers_or_unrecognized_state() {
    let (s, repo) = fixture();
    store(&repo, b"candidate");
    for name in [
        "index.lock",
        "HEAD.lock",
        "refs/heads/main.lock",
        "packed-refs.lock",
        "worktree-recovery",
        "sparse-transition",
        "replay-state",
        "merge-state",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "rebase-merge",
        "future-record",
        "objects/info/alternates",
        "objects/pack/unknown.keep",
        "operations",
        "packed-refs",
        "index",
    ] {
        let path = repo.git_dir().join(name);
        fs::write(&path, b"unknown").unwrap();
        no_change(&s, &repo);
        fs::remove_file(path).unwrap();
    }
    symlink(s.work.join("outside"), repo.git_dir().join("logs")).unwrap();
    failure(s.cogit().args(["gc", "--apply"]));
    fs::remove_file(repo.git_dir().join("logs")).unwrap();
    let writer = gc::shared_guard(&repo).unwrap();
    no_change(&s, &repo);
    drop(writer);
    let workspace = cogit::workspace::guard(&repo, false).unwrap();
    no_change(&s, &repo);
    drop(workspace);
    let objects = File::open(repo.git_dir().join("objects")).unwrap();
    flock(&objects, FlockOperation::NonBlockingLockExclusive).unwrap();
    fs::write(s.work.join("file"), b"pending").unwrap();
    failure(s.cogit().args(["hash-object", "-w", "file"]));
    success(s.cogit().args(["hash-object", "file"]));
    drop(objects);
    success(s.cogit().args(["gc", "--apply"]));
    assert!(pack::loose_ids(&repo).unwrap().is_empty());
    assert!(pack::packed_ids(&repo).unwrap().is_empty());
}

#[test]
fn fail_closed_even_if_the_damaged_copy_is_redundant_or_off_cursor() {
    let (s, repo) = fixture();
    fs::write(s.work.join("file"), "private").unwrap();
    success(s.cogit().args(["pick", "file"]));
    success(s.cogit().arg("undo"));
    fs::write(s.work.join("file"), "other").unwrap();
    success(s.cogit().args(["pick", "file"]));
    let keep = pack::loose_ids(&repo).unwrap();
    let id = store(&repo, b"dead");
    let hash = pack::repack(&repo, &pack::loose_ids(&repo).unwrap()).unwrap();
    let pair = repo
        .git_dir()
        .join(format!("objects/pack/pack-{hash}.pack"));
    let record = fs::read_dir(repo.git_dir())
        .unwrap()
        .flatten()
        .find(|e| e.file_name().as_encoded_bytes().starts_with(b"operation-"))
        .unwrap()
        .path();
    for path in [
        pair.clone(),
        pair.with_extension("idx"),
        loose(&repo, id),
        record,
    ] {
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        no_change(&s, &repo);
        fs::write(path, bytes).unwrap();
    }
    let bytes = fs::read(&pair).unwrap();
    fs::remove_file(&pair).unwrap();
    no_change(&s, &repo);
    fs::write(pair, bytes).unwrap();
    success(s.cogit().args(["gc", "--apply"]));
    assert_eq!(pack::packed_ids(&repo).unwrap(), keep);
}

#[test]
fn backed_up_history_and_split_sparse_index_work_after_gc() {
    let (s, repo) = fixture();
    fs::create_dir(s.work.join("dir")).unwrap();
    fs::write(s.work.join("dir/a"), b"keep").unwrap();
    fs::write(s.work.join("hidden"), b"old").unwrap();
    success(s.cogit().args(["track", "-A"]));
    let old = text(success(s.cogit().args(["save", "first"])));
    fs::write(s.work.join("hidden"), b"new").unwrap();
    success(s.cogit().args(["amend", "replace"]));
    success(s.cogit().arg("pack-refs"));
    success(s.cogit().args(["commit-graph", "write", "--changed-paths"]));
    success(s.cogit().args(["update-index", "--split-index"]));
    success(s.cogit().args(["sparse-checkout", "set", "dir"]));
    store(&repo, b"unused");
    success(s.cogit().args(["gc", "--apply"]));
    success(s.cogit().args(["commit-graph", "verify"]));
    assert!(!s.work.join("hidden").exists());
    assert_eq!(
        success(
            s.git()
                .args(["show", &format!("refs/cogit/backup/{old}:hidden")])
        ),
        b"old"
    );
    success(s.cogit().args(["sparse-checkout", "disable"]));
    assert_eq!(fs::read(s.work.join("hidden")).unwrap(), b"new");
    success(s.cogit().arg("undo"));
    assert_eq!(text(success(s.git().args(["rev-parse", "HEAD"]))), old);
    success(s.cogit().arg("redo"));
    assert_eq!(success(s.git().args(["show", "HEAD:hidden"])), b"new");
}

#[test]
fn checksummed_but_unknown_cursor_or_index_fields_are_not_safe_to_skip() {
    let (s, repo) = fixture();
    fs::write(s.work.join("file"), b"picked").unwrap();
    success(s.cogit().args(["pick", "file"]));
    let id = store(&repo, b"maybe a future root");
    for name in ["operations", "index"] {
        let path = repo.git_dir().join(name);
        let saved = fs::read(&path).unwrap();
        let mut data = saved[..saved.len() - 20].to_vec();
        if name == "operations" {
            data.pop();
            data.extend(format!(",\"future\":\"{id}\"}}").as_bytes());
        } else {
            data.extend(b"FUTR\0\0\0\x14");
            data.extend(id.as_bytes());
        }
        data.extend(Sha1::digest(&data));
        fs::write(&path, data).unwrap();
        no_change(&s, &repo);
        fs::write(path, saved).unwrap();
    }
}

#[test]
fn paused_replay_blocks_gc_and_completed_replay_remains_reversible() {
    for action in ["cherry-pick", "rebase"] {
        let (s, repo) = fixture();
        let file = s.work.join("file");
        fs::write(&file, b"base\n").unwrap();
        success(s.cogit().args(["track", "file"]));
        success(s.cogit().args(["save", "base"]));
        for branch in ["topic", "main"] {
            success(s.cogit().args(["switch", branch]));
            fs::write(&file, format!("{branch}\n")).unwrap();
            success(s.cogit().args(["save", branch, "file"]));
        }
        failure(s.cogit().args([action, "topic"]));
        assert!(repo.git_dir().join("replay-state").is_file());
        no_change(&s, &repo);
        let side = if action == "rebase" { "ours" } else { "theirs" };
        success(s.cogit().args([action, "--continue", "--take", side]));
        success(s.cogit().args(["gc", "--apply"]));
        success(s.cogit().arg("undo"));
        assert_eq!(fs::read(&file).unwrap(), b"main\n");
        success(s.cogit().arg("redo"));
        assert_eq!(fs::read(&file).unwrap(), b"topic\n");
    }
}

#[test]
fn split_graphs_survive_repacking_and_unknown_or_damaged_layers_stop_gc() {
    let (s, repo) = fixture();
    let graph = repo.git_dir().join("objects/info/commit-graphs");
    let manifest = graph.join("commit-graph-chain");
    for subject in ["one", "two"] {
        fs::write(s.work.join("file"), subject).unwrap();
        success(s.cogit().args(["track", "file"]));
        success(s.cogit().args(["save", subject]));
        success(
            s.cogit()
                .args(["commit-graph", "write", "--split", "--changed-paths"]),
        );
    }
    let before = files(&graph);
    let chain = fs::read_to_string(&manifest).unwrap();
    assert_eq!(chain.lines().count(), 2);
    let base = graph.join(format!("graph-{}.graph", chain.lines().next().unwrap()));
    let receipt = repo.git_dir().join("commit-graph.checksum");
    for path in [&base, &manifest, &receipt] {
        let bytes = fs::read(path).unwrap();
        fs::write(path, b"damaged").unwrap();
        no_change(&s, &repo);
        fs::write(path, bytes).unwrap();
    }
    for name in [
        "commit-graph-chain.lock".to_owned(),
        "unknown".to_owned(),
        format!("graph-{}.graph", "a".repeat(40)),
    ] {
        let path = graph.join(name);
        fs::write(&path, b"unexpected").unwrap();
        no_change(&s, &repo);
        fs::remove_file(path).unwrap();
    }
    success(s.cogit().args(["gc", "--apply"]));
    assert_eq!(files(&graph), before);
    success(s.cogit().args(["commit-graph", "write", "--split=replace"]));
    success(s.cogit().args(["gc", "--apply"]));
    success(s.git().args(["commit-graph", "verify"]));
    fs::write(base, b"damaged retired layer").unwrap();
    no_change(&s, &repo);
}
