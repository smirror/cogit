use cogit::repository::{InitStatus, Repository};
use std::fs;
use std::io::ErrorKind;
use tempfile::tempdir;

#[test]
fn discovery_ignores_git_and_finds_the_nearest_work_tree() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let inner = root.join("inner");
    let start = inner.join("a/b");
    fs::create_dir_all(&start).unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    assert_eq!(
        Repository::discover(&start).unwrap_err().kind(),
        ErrorKind::NotFound
    );

    let (_, status) = Repository::init(&root).unwrap();
    assert_eq!(status, InitStatus::Created);
    let repo = Repository::discover(&start).unwrap();
    assert_eq!(repo.work_tree(), root);
    assert_eq!(repo.git_dir(), root.join(".cogit"));

    Repository::init(&inner).unwrap();
    assert_eq!(Repository::discover(&start).unwrap().work_tree(), inner);
}

#[test]
fn incomplete_inner_repository_does_not_select_the_parent() {
    let temp = tempdir().unwrap();
    Repository::init(temp.path()).unwrap();
    let inner = temp.path().join("inner");
    let dir = inner.join(".cogit");
    fs::create_dir_all(dir.join("objects")).unwrap();
    fs::create_dir(dir.join("refs")).unwrap();
    assert_eq!(
        Repository::discover(&inner).unwrap_err().kind(),
        ErrorKind::InvalidData
    );

    let (_, status) = Repository::init(&inner).unwrap();
    assert_eq!(status, InitStatus::Reinitialized);
    assert_eq!(
        fs::read(dir.join("HEAD")).unwrap(),
        b"ref: refs/heads/main\n"
    );
    assert!(dir.join("config").is_file());
    assert!(Repository::discover(&inner).is_ok());
}
