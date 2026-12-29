mod common;

use common::{failure, interrupt_before_cursor, success, Sandbox};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt};
use std::path::{Path, PathBuf};

fn fixture(format: &str) -> Sandbox {
    let s = Sandbox::new();
    success(
        s.cogit()
            .args(["init", &format!("--object-format={format}")]),
    );
    fs::write(s.work.join("a"), "base").unwrap();
    success(s.cogit().args(["track", "a"]));
    success(s.cogit().args(["save", "base"]));
    s
}

// Include empty directories, dangling links and temporary siblings, never following links.
fn snapshot(s: &Sandbox) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
    let mut entries = BTreeMap::new();
    let mut dirs = vec![s.work.parent().unwrap().to_owned()];
    while let Some(dir) = dirs.pop() {
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let data = if meta.is_dir() {
                dirs.push(path.clone());
                Vec::new()
            } else if meta.is_symlink() {
                fs::read_link(&path)
                    .unwrap()
                    .into_os_string()
                    .into_encoded_bytes()
            } else {
                fs::read(&path).unwrap()
            };
            entries.insert(path, (meta.mode(), data));
        }
    }
    entries
}

fn refuse(s: &Sandbox, format: &str, dest: &Path) {
    let before = snapshot(s);
    failure(
        s.cogit()
            .args(["convert", &format!("--object-format={format}")])
            .arg(dest),
    );
    assert_eq!(snapshot(s), before);
}

#[test]
fn refuses_inside_source_and_existing_destinations() {
    let s = fixture("sha1");
    refuse(&s, "sha256", &s.work.join("inside"));
    let dest = s.work.with_file_name("converted");
    fs::create_dir(&dest).unwrap();
    refuse(&s, "sha256", &dest);
    fs::write(dest.join("keep"), "private").unwrap();
    refuse(&s, "sha256", &dest);
    let link = s.work.with_file_name("link");
    symlink(&dest, &link).unwrap();
    refuse(&s, "sha256", &link);
    let dangling = s.work.with_file_name("dangling");
    symlink("missing", &dangling).unwrap();
    refuse(&s, "sha256", &dangling);
}

#[test]
fn refuses_same_format_locked_dirty_or_staged_source() {
    let s = fixture("sha256");
    let dest = s.work.with_file_name("converted");
    refuse(&s, "sha256", &dest);
    let lock = s.work.join(".cogit/index.lock");
    fs::write(&lock, "busy").unwrap();
    refuse(&s, "sha1", &dest);
    fs::remove_file(lock).unwrap();
    fs::write(s.work.join("a"), "edited").unwrap();
    refuse(&s, "sha1", &dest);
    success(s.git().args(["add", "a"]));
    refuse(&s, "sha1", &dest);
}

#[test]
fn refuses_pending_recovery_without_consuming_it() {
    let s = fixture("sha1");
    let cursor = s.work.join(".cogit/operations");
    let before = fs::read(&cursor).unwrap();
    fs::write(s.work.join("a"), "next").unwrap();
    success(s.cogit().args(["save", "next"]));
    interrupt_before_cursor(&s, &before, &fs::read(cursor).unwrap());
    refuse(&s, "sha256", &s.work.with_file_name("converted"));
}

#[test]
fn damaged_loose_object_leaves_no_output() {
    let s = fixture("sha1");
    let id = String::from_utf8(success(s.git().args(["rev-parse", "HEAD:a"]))).unwrap();
    let (dir, name) = id.trim().split_at(2);
    let blob = s.work.join(".cogit/objects").join(dir).join(name);
    fs::remove_file(&blob).unwrap();
    fs::write(blob, "not zlib").unwrap();
    refuse(&s, "sha256", &s.work.with_file_name("converted"));
}

#[test]
fn packed_split_source_converts_to_loose_objects_and_standalone_index() {
    for (from, to) in [("sha1", "sha256"), ("sha256", "sha1")] {
        let mut s = fixture(from);
        // Reverse-index sidecars are intentionally outside the maintenance inventory.
        success(
            s.git()
                .args(["-c", "pack.writeReverseIndex=false", "repack", "-adn"]),
        );
        success(s.cogit().args(["multi-pack-index", "write"]));
        success(s.cogit().args(["commit-graph", "write", "--split"]));
        success(s.cogit().args(["update-index", "--split-index"]));
        fs::write(s.work.join("private"), "local").unwrap();
        symlink("missing", s.work.join("local-link")).unwrap();
        let before = snapshot(&s);
        let dest = s.work.with_file_name("converted");
        success(
            s.cogit()
                .args(["convert", &format!("--object-format={to}")])
                .arg(&dest),
        );
        let mut after = snapshot(&s);
        for name in ["private", "local-link"] {
            assert!(!after.contains_key(&dest.join(name)));
        }
        after.retain(|path, _| !path.starts_with(&dest));
        assert_eq!(after, before);
        s.work = dest;
        let meta = s.work.join(".cogit");
        assert_eq!(fs::read(s.work.join("a")).unwrap(), b"base");
        assert_eq!(
            &fs::read(meta.join("index")).unwrap()[..12],
            b"DIRC\0\0\0\x02\0\0\0\x01"
        );
        for entry in fs::read_dir(&meta).unwrap() {
            let name = entry.unwrap().file_name();
            assert!(!name.as_encoded_bytes().starts_with(b"sharedindex."));
        }
        for dir in ["objects/pack", "objects/info"] {
            let path = meta.join(dir);
            assert!(fs::read_dir(path).unwrap().next().is_none());
        }
        assert_eq!(
            success(s.git().args(["rev-parse", "--show-object-format"])),
            format!("{to}\n").as_bytes()
        );
        assert!(success(s.git().args(["status", "--porcelain", "-uno"])).is_empty());
        success(s.git().args(["fsck", "--strict"]));
    }
}
