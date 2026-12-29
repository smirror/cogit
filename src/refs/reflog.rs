//! Reflogs record effective object IDs. They neither read nor advance the
//! workspace's undo cursor; replay is itself another ref movement.
use super::*;
use crate::object::commit::Signature;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::time::{SystemTime, UNIX_EPOCH};

const ZERO: ObjectId = ObjectId::from_bytes([0; 20]);

fn identity() -> io::Result<Signature> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid("invalid system time"))?;
    let date = match std::env::var("GIT_COMMITTER_DATE") {
        Ok(s) => match chrono::DateTime::parse_from_rfc3339(&s) {
            Ok(dt) => format!("{} {}", dt.timestamp(), dt.format("%z")),
            Err(_) => s.trim_start_matches('@').to_owned(),
        },
        Err(_) => format!("{} +0000", now.as_secs()),
    };
    // Plumbing and branch movement must also work before identity setup.
    let name = std::env::var("GIT_COMMITTER_NAME").unwrap_or_else(|_| "cogit".into());
    let email = std::env::var("GIT_COMMITTER_EMAIL").unwrap_or_else(|_| "cogit@localhost".into());
    Signature::new(name.trim(), email.trim(), &date)
}

fn effective<'a>(values: &'a Values, mut name: &'a str) -> io::Result<ObjectId> {
    for _ in 0..MAX_DEPTH {
        match values
            .get(name)
            .ok_or_else(|| invalid("missing symbolic ref target"))?
        {
            None => return Ok(ZERO),
            Some(value) => match value.strip_prefix("ref: ") {
                Some(target) => name = target,
                None => return value.parse().map_err(|_| invalid("invalid ref ID")),
            },
        }
    }
    Err(invalid("invalid symbolic ref chain"))
}

pub(super) struct Logs(Vec<(File, String)>);

impl Logs {
    fn validate_file(file: &File) -> io::Result<()> {
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(invalid("unsafe reflog file"));
        }
        if meta.len() != 0 {
            let mut tail = [0];
            file.read_exact_at(&mut tail, meta.len() - 1)?;
            if tail[0] != b'\n' {
                return Err(invalid("incomplete reflog; inspect before updating"));
            }
        }
        Ok(())
    }

    // Checkout publishes the index before the ref. Catch unsafe paths before
    // the worktree journal starts, without creating a log for a read lock.
    pub(super) fn preflight(repo: &Repository, name: &str) -> io::Result<()> {
        validate(name)?;
        let path = format!("logs/{name}");
        match regular(repo, &path) {
            Ok(file) => Self::validate_file(&file)?,
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        check_unlocked(repo, &path)
    }

    fn open(repo: &Repository, name: &str) -> io::Result<File> {
        validate(name)?;
        let path = format!("logs/{name}");
        let (dir, leaf) = path_parent(repo, &path, true)?;
        check_unlocked(repo, &path)?;
        let flags = OFlags::RDWR
            | OFlags::APPEND
            | OFlags::CREATE
            | OFlags::CLOEXEC
            | OFlags::NONBLOCK
            | OFlags::NOFOLLOW;
        let file = File::from(openat(dir, leaf, flags, Mode::from_raw_mode(0o666))?);
        Self::validate_file(&file)?;
        #[cfg(target_vendor = "apple")]
        exact_component(&file, leaf)?;
        Ok(file)
    }

    /// Open checked append handles before publishing. A failed compare-and-swap
    /// must not leave a movement record, even when another name was involved.
    pub(super) fn prepare(
        repo: &Repository,
        before: &Values,
        after: &Values,
        action: &str,
    ) -> io::Result<Self> {
        let mut logs = Vec::new();
        if before != after {
            let who = identity()?;
            for (name, old) in before {
                let from = effective(before, name)?;
                let to = effective(after, name)?;
                if from == to && old == &after[name] {
                    continue;
                }
                let file = Self::open(repo, name)?;
                let message = if name == "HEAD" && old != &after[name] && action == "switch" {
                    // Equal-ID checkouts are only distinguishable by name.
                    let label = |value: &Option<String>| {
                        value
                            .as_deref()
                            .unwrap_or_default()
                            .trim_start_matches("ref: refs/heads/")
                            .to_string()
                    };
                    format!(
                        "checkout: moving from {} to {}",
                        label(old),
                        label(&after[name])
                    )
                } else {
                    format!("cogit: {action}")
                };
                let line = format!("{from} {to} {}\t{message}\n", who.as_str());
                logs.push((file, line));
            }
        }
        Ok(Self(logs))
    }

    pub(super) fn append(self) -> io::Result<()> {
        for (file, line) in self.0 {
            append_line(&file, &line)?;
        }
        Ok(())
    }
}

fn append_line(mut file: &File, line: &str) -> io::Result<()> {
    file.write_all(line.as_bytes())?;
    file.sync_data()
}

/// Checkout can publish either HEAD alone or the entire symbolic chain. All
/// members of that chain share the same effective old and new IDs.
pub(super) struct HeadLogs {
    who: Signature,
    files: Vec<File>,
}

impl HeadLogs {
    pub(super) fn open(repo: &Repository, names: &[String]) -> io::Result<Self> {
        let who = identity()?;
        let files = names
            .iter()
            .map(|name| Logs::open(repo, name))
            .collect::<io::Result<_>>()?;
        Ok(Self { who, files })
    }

    pub(super) fn append(
        &self,
        from: Option<ObjectId>,
        to: Option<ObjectId>,
        message: &str,
        switch: bool,
    ) -> io::Result<()> {
        if !switch && from == to {
            return Ok(());
        }
        let line = format!(
            "{} {} {}\t{message}\n",
            from.unwrap_or(ZERO),
            to.unwrap_or(ZERO),
            self.who.as_str()
        );
        let files = if switch {
            &self.files[..1]
        } else {
            &self.files[..]
        };
        for file in files {
            append_line(file, &line)?;
        }
        Ok(())
    }
}

impl Repository {
    /// Newest first, including deletion records and same-ID checkouts. Native
    /// Git can omit the tab when an update has no descriptive message.
    pub fn reflog(&self, spec: &str) -> io::Result<String> {
        let name = if spec == "HEAD" || spec.starts_with("refs/") {
            spec.to_owned()
        } else {
            format!("refs/heads/{spec}")
        };
        validate(&name)?;
        let file = regular(self, &format!("logs/{name}"))?;
        let mut data = String::new();
        const LIMIT: u64 = 16 * 1024 * 1024;
        file.take(LIMIT + 1).read_to_string(&mut data)?;
        let bad = || invalid("invalid or oversized reflog");
        if data.len() as u64 > LIMIT || (!data.is_empty() && !data.ends_with('\n')) {
            return Err(bad());
        }
        let mut out = String::new();
        use std::fmt::Write;
        for (i, line) in data.lines().rev().enumerate() {
            let (old, rest) = line.split_once(' ').ok_or_else(bad)?;
            let (new, rest) = rest.split_once(' ').ok_or_else(bad)?;
            let (who, msg) = rest.split_once('\t').unwrap_or((rest, ""));
            old.parse::<ObjectId>().map_err(|_| bad())?;
            new.parse::<ObjectId>().map_err(|_| bad())?;
            crate::object::tag::parse_signature(who)?;
            if msg.chars().any(char::is_control) {
                return Err(bad());
            }
            writeln!(out, "{new} {spec}@{{{i}}}: {msg}").unwrap();
        }
        Ok(out)
    }
}
