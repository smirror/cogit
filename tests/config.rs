mod common;
use common::{failure, success, Sandbox};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::process::Command;

// The standard fixture supplies both identities; leave its fixed dates intact.
fn local(mut cmd: Command) -> Command {
    for role in ["AUTHOR", "COMMITTER"] {
        for field in ["NAME", "EMAIL"] {
            cmd.env_remove(format!("GIT_{role}_{field}"));
        }
    }
    cmd
}

fn setup() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    success(s.cogit().args(["config", "user.name", "CoGit User"]));
    success(s.cogit().args(["config", "user.email", "user@example.org"]));
    s
}

#[test]
fn isolated_global_identity_is_independent_and_has_lowest_priority() {
    let s = Sandbox::new();
    let home = s.work.parent().unwrap().join("home");
    let git = home.join(".gitconfig");
    let original = b"[user]\nname = Git Only\nemail = git@example.com\n";
    fs::write(&git, original).unwrap();
    success(
        s.cogit()
            .args(["config", "--global", "user.name", "Global"]),
    );
    success(
        s.cogit()
            .args(["config", "--global", "user.email", "global@example.org"]),
    );
    assert_eq!(
        success(s.cogit().args(["config", "--global", "--list"])),
        b"user.name=Global\nuser.email=global@example.org\n"
    );
    success(s.cogit().arg("init"));
    assert!(success(s.cogit().args(["config", "--list"])).is_empty());
    fs::write(s.work.join("a"), "1").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(local(s.cogit()).args(["save", "first"]));
    let ident = || success(s.git().args(["log", "-1", "--format=%an %ae %cn %ce"]));
    assert_eq!(
        ident(),
        b"Global global@example.org Global global@example.org\n"
    );
    success(s.cogit().args(["config", "user.name", "Local"]));
    fs::write(s.work.join("a"), "2").unwrap();
    success(
        local(s.cogit())
            .env("GIT_AUTHOR_NAME", "Env")
            .env("GIT_COMMITTER_EMAIL", "env@example.com")
            .args(["save", "second"]),
    );
    assert_eq!(ident(), b"Env global@example.org Local env@example.com\n");
    success(
        s.cogit()
            .args(["config", "--global", "--unset", "user.email"]),
    );
    fs::write(s.work.join("a"), "3").unwrap();
    failure(local(s.cogit()).args(["save", "missing"]));
    let config = home.join(".cogitconfig");
    let before = fs::read(&config).unwrap();
    fs::write(home.join(".cogitconfig.lock"), "busy").unwrap();
    failure(s.cogit().args(["config", "--global", "user.name", "other"]));
    assert_eq!(fs::read(&config).unwrap(), before);
    fs::remove_file(home.join(".cogitconfig.lock")).unwrap();
    fs::remove_file(&config).unwrap();
    symlink(&git, &config).unwrap();
    failure(s.cogit().args(["config", "--global", "user.name", "other"]));
    failure(s.cogit().args(["config", "--global", "--list"]));
    assert_eq!(fs::read(git).unwrap(), original);
}

#[test]
fn local_identity_matches_git_and_environment_overrides_individual_fields() {
    let s = setup();
    let work = &s.work;
    fs::write(work.join("note"), b"A").unwrap();
    success(s.cogit().args(["add", "note"]));
    fs::write(work.join("note"), b"B").unwrap();
    let tree = success(s.cogit().arg("write-tree"));
    let id = std::str::from_utf8(&tree).unwrap().trim();
    let args = ["commit-tree", id, "-m", "local"];
    let git = success(local(s.git()).args(args));
    assert_eq!(success(local(s.cogit()).args(args)), git);
    assert_eq!(success(local(s.cogit()).args(["save", "-m", "local"])), git);
    assert_eq!(success(s.git().args(["show", "HEAD:note"])), b"A");
    assert_eq!(fs::read(work.join("note")).unwrap(), b"B");
    let override_ = |mut cmd: Command| {
        cmd.env("GIT_AUTHOR_NAME", "Other Author")
            .env("GIT_COMMITTER_EMAIL", "other@example.org");
        cmd
    };
    assert_eq!(
        success(override_(local(s.cogit())).args(args)),
        success(override_(local(s.git())).args(args))
    );
    failure(local(s.cogit()).env("GIT_AUTHOR_NAME", "").args(args));
    success(s.cogit().args(["add", "note"]));
    success(local(s.cogit()).args(["commit", "-m", "second"]));
    assert_eq!(
        success(s.git().args(["log", "-1", "--format=%an <%ce>"])),
        b"CoGit User <user@example.org>\n"
    );
}

#[test]
fn config_round_trips_with_git_and_preserves_unrelated_settings() {
    let s = Sandbox::new();
    let w = &s.work;
    failure(s.cogit().args(["config", "user.name", "No repo"]));
    success(s.cogit().arg("init"));
    let path = w.join(".cogit/config");
    let prefix =
        "[core]\r\n\trepositoryformatversion = 0\r\n# keep this\r\n[other]\r\n name = keep\r\n";
    fs::write(
        &path,
        format!(
            "{prefix}[UsEr]\r\n  Name = old # keep comment\r\n[user \"sub\"]\r\n name = other\r\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::create_dir(w.join("sub")).unwrap();
    let name = "Alice \"A\" #1; 雪 \\ Developer";
    success(
        s.cogit()
            .current_dir(w.join("sub"))
            .args(["config", "USER.NAME", name]),
    );
    assert_eq!(
        success(s.git().args(["config", "--local", "user.name"])),
        format!("{name}\n").as_bytes()
    );
    assert_eq!(
        success(s.cogit().args(["config", "user.name"])),
        format!("{name}\n").as_bytes()
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.starts_with(prefix)
            && text.contains("# keep comment")
            && text.ends_with(" name = other\r\n")
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    success(s.git().args(["config", "--local", "user.name", "Git #2"]));
    success(s.cogit().args(["config", "user.email", "u@example.org"]));
    assert_eq!(
        success(s.cogit().args(["config", "--get", "user.name"])),
        b"Git #2\n"
    );
    assert_eq!(
        success(s.cogit().args(["config", "--list"])),
        b"user.name=Git #2\nuser.email=u@example.org\n"
    );
    success(s.cogit().args(["config", "--unset", "user.email"]));
    failure(s.cogit().args(["config", "user.email"]));
    assert_eq!(
        success(s.cogit().args(["config", "--list"])),
        b"user.name=Git #2\n"
    );
    success(s.cogit().arg("init"));
    assert_eq!(
        success(s.cogit().args(["config", "user.name"])),
        b"Git #2\n"
    );
}

#[test]
fn invalid_or_unsafe_updates_leave_local_config_and_other_locks_alone() {
    let s = setup();
    let dir = s.work.join(".cogit");
    let path = dir.join("config");
    let lock = dir.join("config.lock");
    let before = fs::read(&path).unwrap();
    for (key, value) in [
        ("user.name", " "),
        ("user.name", "bad\n[core]"),
        ("user.name", "<bad>"),
        ("user.name", "W\u{ffff}"),
        ("user.email", "two words"),
        ("core.bare", "true"),
        ("user.name", "\"\""),
    ] {
        failure(s.cogit().args(["config", key, value]));
    }
    failure(s.cogit().args(["config", "--get", "user.name", "ignored"]));
    failure(
        s.cogit()
            .args(["config", "--unset", "user.name", "ignored"]),
    );
    success(
        s.cogit()
            .args(["config", "--global", "user.name", "outside"]),
    );
    assert!(!lock.exists());
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::write(&lock, b"other writer").unwrap();
    failure(s.cogit().args(["config", "user.name", "overwrite"]));
    assert_eq!(fs::read(&lock).unwrap(), b"other writer");
    fs::remove_file(&lock).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    let saved = dir.join("backup");
    fs::rename(&path, &saved).unwrap();
    symlink(&saved, &path).unwrap();
    failure(s.cogit().args(["config", "user.name", "overwrite"]));
    assert_eq!(fs::read(&saved).unwrap(), before);
    fs::remove_file(&path).unwrap();
    for malformed in [
        "[user]\nname = \"unclosed\n",
        "[user]\nname = one\nname = two\n",
        "[include]\npath=./other\n",
    ] {
        fs::write(&path, malformed).unwrap();
        failure(s.cogit().args(["config", "user.name", "new"]));
        assert_eq!(fs::read_to_string(&path).unwrap(), malformed);
        assert!(!lock.exists());
    }
}

#[test]
fn merge_commit_uses_repository_identity_without_environment() {
    let s = setup();
    let add = |file: &str| {
        fs::write(s.work.join(file), file).unwrap();
        success(s.cogit().args(["add", file]));
        success(local(s.cogit()).args(["commit", "-m", file]));
    };
    add("base");
    success(s.cogit().args(["branch", "topic"]));
    add("left");
    success(s.cogit().args(["switch", "topic"]));
    add("right");
    success(s.cogit().args(["switch", "main"]));
    success(local(s.cogit()).args(["merge", "topic"]));
    assert_eq!(
        success(
            s.git()
                .args(["log", "-1", "--format=%an <%ae> / %cn <%ce>"])
        ),
        b"CoGit User <user@example.org> / CoGit User <user@example.org>\n"
    );
    success(s.git().args(["fsck", "--full", "--strict"]));
}
