mod common;

use cogit::repository::Repository;
use common::{success, Sandbox};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut result = BTreeMap::new();
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            result.extend(snapshot(&path));
            result.insert(path, None);
        } else {
            result.insert(path.clone(), Some(fs::read(path).unwrap()));
        }
    }
    result
}

#[test]
fn git_sha256_repository_rejects_sha1_ids_and_reinitialization_before_any_write() {
    let s = Sandbox::new();
    success(
        s.git_raw()
            .args(["init", "--bare", "--object-format=sha256", ".cogit"]),
    );
    assert_eq!(
        success(s.git().args(["rev-parse", "--show-object-format"])),
        b"sha256\n"
    );
    fs::write(s.work.join("file"), b"example").unwrap();
    let id = success(s.cogit().args(["hash-object", "-w", "file"]));
    assert_eq!(id, success(s.git().args(["hash-object", "file"])));
    let id = std::str::from_utf8(&id).unwrap().trim();
    assert_eq!(id.len(), 64);
    let before = snapshot(&s.work);
    let zero = "0".repeat(40);
    let empty_tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    for args in [
        &["init", "--object-format=sha1"][..],
        &["update-ref", "refs/tags/wrong", id, &zero],
        &["commit-tree", empty_tree, "-m", "invalid"],
        &["update-ref", "HEAD", empty_tree, &zero],
        &["cat-file", "-p", empty_tree],
        &["rev-parse", empty_tree],
    ] {
        let result = s.cogit().args(args).output().unwrap();
        assert!(
            !result.status.success() && result.stdout.is_empty(),
            "{args:?}: {result:?}"
        );
        assert!(!result.stderr.is_empty());
        assert_eq!(snapshot(&s.work), before, "{args:?}");
    }
}

#[test]
fn format_checks_fail_closed_before_repair_and_never_fall_back_to_outer_repo() {
    let s = Sandbox::new();
    Repository::init(&s.work).unwrap();
    let inner = s.work.join("nested");
    fs::create_dir(&inner).unwrap();
    let (repo, _) = Repository::init(&inner).unwrap();
    let config = repo.git_dir().join("config");
    fs::remove_dir(repo.git_dir().join("refs/tags")).unwrap();
    for unsupported in [
        "[core]\nRepositoryFormatVersion = 2\n",
        "[CoRe]\nrepositoryformatversion = 1\n[EXTENSIONS]\nobjectFormat = sha256\nobjectformat=sha256\n",
        "[core]\nrepositoryformatversion=1\n[extensions]\nobjectFormat=sha256\ncompatObjectFormat=sha1\n",
        "[core]\nrepositoryformatversion=1\n[extensions]\nobjectFormat=other\n",
        "[core]\nrepositoryformatversion = 0\n[extensions]\nobjectFormat = sha256\n",
        "[extensions]\nrefStorage = reftable\n",
        "[core]\nrepositoryformatversion=1\nrepositoryformatversion=0\n",
        "[include]\npath = ../elsewhere\n",
        "[core] repositoryformatversion = 1\n",
    ] {
        fs::write(&config, unsupported).unwrap();
        let before = snapshot(&s.work);
        assert!(Repository::discover(&inner).is_err(), "{unsupported}");
        assert!(Repository::init(&inner).is_err(), "{unsupported}");
        assert_eq!(snapshot(&s.work), before);
    }
    fs::write(config, "[CoRe]\n RepositoryFormatVersion = 0 # Git SHA-1\n").unwrap();
    assert!(Repository::discover(&inner).is_ok());
}
