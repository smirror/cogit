mod common;

use cogit::repository::Repository;
use common::{failure, success, success_with_input, Sandbox};
use std::fs;
use std::sync::Barrier;

fn setup() -> (Sandbox, String, String) {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    let tree = success_with_input(s.cogit().arg("mktree"), b"");
    let tree = std::str::from_utf8(&tree).unwrap().trim();
    let commit = |msg| {
        String::from_utf8(success(s.cogit().args(["commit-tree", tree, "-m", msg])))
            .unwrap()
            .trim()
            .to_owned()
    };
    let one = commit("one");
    let two = commit("two");
    (s, one, two)
}

#[test]
fn unborn_symbolic_and_detached_head_interoperate_with_git() {
    let (s, first, second) = setup();
    let root = s.work.join(".cogit");
    let zero = "0".repeat(40);
    let repo = Repository::discover(&s.work).unwrap();
    let initial = repo.resolve_ref("HEAD").unwrap();
    assert_eq!(initial.target(), "refs/heads/main");
    assert_eq!(initial.id, None);
    failure(s.cogit().args(["rev-parse", "HEAD"]));
    failure(s.cogit().args(["update-ref", "HEAD", &first]));
    failure(s.cogit().args(["update-ref", "HEAD", &first, &second]));
    assert!(!root.join("refs/heads/main").exists());
    success(s.cogit().args(["update-ref", "HEAD", &first, &zero]));
    assert_eq!(
        fs::read(root.join("HEAD")).unwrap(),
        b"ref: refs/heads/main\n"
    );
    for name in ["HEAD", "main", "refs/heads/main", &first] {
        let expected = success(s.git().args(["rev-parse", name]));
        assert_eq!(success(s.cogit().args(["rev-parse", name])), expected);
        assert_eq!(success(s.cogit().args(["rev", name])), expected);
    }
    success(s.git().args(["update-ref", "HEAD", &second, &first]));
    assert_eq!(
        success(s.cogit().args(["cat-file", "-p", "HEAD"])),
        success(s.git().args(["cat-file", "-p", &second]))
    );
    failure(s.cogit().args(["update-ref", "HEAD", &first, &first]));
    assert_eq!(
        success(s.git().args(["rev-parse", "HEAD"])),
        format!("{second}\n").as_bytes()
    );
    success(
        s.cogit()
            .args(["update-ref", "refs/heads/feature/x", &first, &zero]),
    );
    assert_eq!(
        success(s.cogit().args(["rev", "feature/x"])),
        format!("{first}\n").as_bytes()
    );
    success(s.git().args(["update-ref", "--no-deref", "HEAD", &first]));
    assert_eq!(repo.resolve_ref("HEAD").unwrap().target(), "HEAD");
    success(s.cogit().args(["update-ref", "HEAD", &second, &first]));
    assert_eq!(
        fs::read_to_string(root.join("HEAD")).unwrap(),
        format!("{second}\n")
    );
    assert_eq!(
        success(s.git().args(["rev-parse", "HEAD"])),
        format!("{second}\n").as_bytes()
    );
}

#[test]
fn concurrent_writers_cannot_both_replace_the_same_old_id() {
    let (s, a, b) = setup();
    let repo = Repository::discover(&s.work).unwrap();
    let barrier = Barrier::new(2);
    let race = |id: &str| {
        barrier.wait();
        repo.update_ref("HEAD", id.parse().unwrap(), None).is_ok()
    };
    let (first, second) = std::thread::scope(|scope| {
        let one = scope.spawn(|| race(&a));
        let two = scope.spawn(|| race(&b));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_ne!(first, second);
    let winner = if first { &a } else { &b };
    assert_eq!(
        success(s.git().args(["rev-parse", "HEAD"])),
        format!("{winner}\n").as_bytes()
    );
    let foreign = repo.git_dir().join("refs/heads/main.lock");
    fs::write(&foreign, b"other writer").unwrap();
    failure(s.cogit().args(["update-ref", "HEAD", &b, winner]));
    assert_eq!(fs::read(foreign).unwrap(), b"other writer");
    assert!(!repo.git_dir().join("HEAD.lock").exists());
    assert_eq!(
        repo.resolve_ref("HEAD").unwrap().id,
        Some(winner.parse().unwrap())
    );
}

#[test]
fn invalid_names_cycles_missing_targets_and_bad_ids_are_rejected() {
    let (s, first, _) = setup();
    let repo = Repository::discover(&s.work).unwrap();
    let oid = first.parse().unwrap();
    for name in [
        "../escape",
        "refs/../config",
        "refs/heads/x.lock",
        "refs/heads/.hidden",
        "refs//b",
        "refs/heads/",
        "refs/a@{b",
        "refs/a:b",
        "refs/a\nb",
        "refs/a..b",
        "refs/a\\b",
        "refs/a\0b",
        "/absolute",
        ".git/HEAD",
    ] {
        assert!(repo.resolve_ref(name).is_err(), "{name:?}");
        assert!(repo.update_ref(name, oid, None).is_err());
    }
    let main = repo.git_dir().join("refs/heads/main");
    fs::write(
        repo.git_dir().join("refs/heads/b"),
        "ref: refs/heads/main\n",
    )
    .unwrap();
    for contents in [
        "ref: refs/heads/b\n",
        "ref: refs/../config\n",
        "ref: ../HEAD\n",
        "not an oid\n",
        &"0".repeat(40),
        &format!("{first}\nextra"),
    ] {
        fs::write(&main, contents).unwrap();
        failure(s.cogit().args(["rev-parse", "HEAD"]));
        assert!(repo.update_ref("HEAD", oid, None).is_err());
        assert_eq!(fs::read_to_string(&main).unwrap(), contents);
    }
    let tree = success_with_input(s.cogit().arg("mktree"), b"");
    let tree = std::str::from_utf8(&tree).unwrap().trim();
    for bad in [tree, &"a".repeat(40), "zz"] {
        failure(
            s.cogit()
                .args(["update-ref", "refs/heads/new", bad, &"0".repeat(40)]),
        );
    }
    assert!(!repo.git_dir().join("refs/heads/new").exists());
}

#[cfg(unix)]
#[test]
fn symbolic_files_and_directories_cannot_redirect_updates() {
    use std::os::unix::fs::symlink;
    let (s, first, second) = setup();
    let repo = Repository::discover(&s.work).unwrap();
    let git = s.work.join(".git");
    fs::create_dir(&git).unwrap();
    fs::write(git.join("data"), &first).unwrap();
    let heads = repo.git_dir().join("refs/heads");
    symlink(&git, heads.join("dir")).unwrap();
    symlink(git.join("data"), heads.join("link")).unwrap();
    for name in [
        "refs/heads/dir/new",
        "refs/heads/dir/data",
        "refs/heads/link",
    ] {
        assert!(repo.resolve_ref(name).is_err());
        for old in [None, Some(first.parse().unwrap())] {
            assert!(repo.update_ref(name, second.parse().unwrap(), old).is_err());
        }
    }
    assert_eq!(fs::read_to_string(git.join("data")).unwrap(), first);
    assert_eq!(fs::read_dir(git).unwrap().count(), 1);
}

#[test]
fn one_repository_handle_observes_every_repack_by_another_writer() {
    let (s, one, two) = setup();
    let repo = Repository::discover(&s.work).unwrap();
    let id = || repo.resolve_ref("refs/heads/topic").unwrap().id;
    let set = |id: &str| {
        success(s.git().args(["update-ref", "refs/heads/topic", id]));
        success(s.git().args(["pack-refs", "--all", "--prune"]));
        assert!(!s.work.join(".cogit/refs/heads/topic").exists());
    };
    assert_eq!(id(), None);
    for tip in [&one, &two, &one] {
        set(tip);
        // The second lookup may reuse the first decoded file.
        for _ in 0..2 {
            assert_eq!(id().unwrap().to_string(), *tip);
        }
    }
    success(s.git().args(["update-ref", "-d", "refs/heads/topic"]));
    assert_eq!(id(), None);
    // A hit never hides later damage.
    set(&two);
    assert_eq!(id().unwrap().to_string(), two);
    fs::write(s.work.join(".cogit/packed-refs"), "damaged\n").unwrap();
    assert!(repo.resolve_ref("refs/heads/topic").is_err());
}
