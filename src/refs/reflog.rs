//! Reflogs record effective object IDs. They neither read nor advance the
//! workspace's undo cursor; replay is itself another ref movement.
mod expire;
mod rename;
mod rewrite;
mod slots;
pub(super) use slots::prepare_slot;

use super::*;
use crate::object::commit::Signature;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn identity() -> io::Result<Signature> {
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

fn effective<'a>(hash: HashKind, values: &'a Values, mut name: &'a str) -> io::Result<ObjectId> {
    for _ in 0..MAX_DEPTH {
        match values
            .get(name)
            .ok_or_else(|| invalid("missing symbolic ref target"))?
        {
            None => return Ok(hash.zero()),
            Some(value) => match value.strip_prefix("ref: ") {
                Some(target) => name = target,
                None => return hash.parse(value).map_err(|_| invalid("invalid ref ID")),
            },
        }
    }
    Err(invalid("invalid symbolic ref chain"))
}

pub(super) struct Logs<'a> {
    appends: Vec<(File, String)>,
    rename: Option<rename::Rename<'a>>,
}

impl<'a> Logs<'a> {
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

    // Never extend a log containing IDs from a different object format.
    // Only inspect the two ID fields; native messages need not be UTF-8.
    // Return whether the last movement was a deletion.
    fn check_append(file: &File, hash: HashKind) -> io::Result<bool> {
        use std::io::{BufRead, BufReader};
        Self::validate_file(file)?;
        let mut log = BufReader::new(file.take(LIMIT + 1));
        let mut line = Vec::new();
        let mut remaining = LIMIT;
        let mut deleted = false;
        loop {
            line.clear();
            let len = log.read_until(b'\n', &mut line)?;
            if len == 0 {
                return Ok(deleted);
            }
            if len as u64 > remaining || !line.ends_with(b"\n") {
                return Err(invalid("invalid or oversized reflog"));
            }
            remaining -= len as u64;
            let mut fields = line.splitn(3, |&b| b == b' ');
            for field in 0..2 {
                let id = fields.next().unwrap_or_default();
                if id.len() != hash.hex_len() || !id.iter().all(u8::is_ascii_hexdigit) {
                    return Err(invalid("invalid reflog ID"));
                }
                if field == 1 {
                    deleted = id.iter().all(|&b| b == b'0');
                }
            }
        }
    }

    // Checkout publishes the index before the ref. Catch unsafe paths before
    // the worktree journal starts, without creating a log for a read lock.
    pub(super) fn preflight(repo: &Repository, name: &str) -> io::Result<()> {
        validate(name)?;
        let path = format!("logs/{name}");
        match regular(repo, &path) {
            Ok(file) => {
                Self::check_append(&file, repo.hash_kind())?;
            }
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
        Self::check_append(&file, repo.hash_kind())?;
        #[cfg(target_vendor = "apple")]
        exact_component(&file, leaf)?;
        Ok(file)
    }

    /// Open checked append handles before publishing. A failed compare-and-swap
    /// must not leave a movement record, even when another name was involved.
    pub(super) fn prepare(
        repo: &Repository,
        before: &'a Values,
        after: &Values,
        action: &str,
    ) -> io::Result<Self> {
        let mut logs = Vec::new();
        let mut rename = None;
        if before != after {
            let who = identity()?;
            let pair = rename::branches(before, after);
            if let Some((src, dst)) = pair {
                let id = effective(repo.hash_kind(), before, src)?;
                let line = format!(
                    "{id} {id} {}\tBranch: renamed {src} to {dst}\n",
                    who.as_str()
                );
                rename = Some(rename::Rename::stage(repo, src, dst, &line)?);
            }
            for (name, old) in before {
                if pair.is_some_and(|(src, dst)| name == src || name == dst) {
                    continue;
                }
                let from = effective(repo.hash_kind(), before, name)?;
                let to = effective(repo.hash_kind(), after, name)?;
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
        Ok(Self {
            appends: logs,
            rename,
        })
    }

    pub(super) fn append(self) -> io::Result<()> {
        if let Some(rename) = self.rename {
            rename.retire()?;
        }
        for (file, line) in self.appends {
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
    hash: HashKind,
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
        Ok(Self {
            hash: repo.hash_kind(),
            who,
            files,
        })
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
            from.unwrap_or_else(|| self.hash.zero()),
            to.unwrap_or_else(|| self.hash.zero()),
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

const LIMIT: u64 = 16 * 1024 * 1024;

pub(super) fn log_name(spec: &str) -> io::Result<String> {
    let name = if spec == "HEAD" || spec.starts_with("refs/") {
        spec.to_owned()
    } else {
        format!("refs/heads/{spec}")
    };
    validate(&name)?;
    Ok(name)
}

fn branch_log(repo: &Repository, spec: &str) -> io::Result<String> {
    let name = log_name(spec)?;
    if name != "HEAD" && !name.starts_with("refs/heads/") {
        return Err(invalid("expected HEAD or a local branch reflog"));
    }
    if spec != name && repo.resolve_ref(&format!("refs/tags/{spec}"))?.id.is_some() {
        return Err(invalid("specify an unambiguous refs/heads/... name"));
    }
    Ok(name)
}

fn read_log(repo: &Repository, name: &str) -> io::Result<String> {
    if repo.reftable()? {
        return reftable::log(repo, name);
    }
    let file = slots::read(repo, name)?;
    Logs::validate_file(&file)?;
    let mut data = String::new();
    file.take(LIMIT + 1).read_to_string(&mut data)?;
    Ok(data)
}

// File order is authoritative, including ties and clock skew. Keep the source
// bytes alongside the logical record: expiry must not normalize survivors.
struct Entry<'a> {
    old: ObjectId,
    new: ObjectId,
    seconds: u64,
    message: &'a str,
    raw: &'a str,
}

fn parse(hash: HashKind, data: &str) -> io::Result<Vec<Entry<'_>>> {
    let bad = || invalid("invalid or oversized reflog");
    if data.len() as u64 > LIMIT || (!data.is_empty() && !data.ends_with('\n')) {
        return Err(bad());
    }
    data.split_inclusive('\n')
        .map(|raw| {
            let line = raw.strip_suffix('\n').ok_or_else(bad)?;
            let (old, rest) = line.split_once(' ').ok_or_else(bad)?;
            let (new, rest) = rest.split_once(' ').ok_or_else(bad)?;
            let (who, message) = rest.split_once('\t').unwrap_or((rest, ""));
            let old = hash.parse(old).map_err(|_| bad())?;
            let new = hash.parse(new).map_err(|_| bad())?;
            crate::object::tag::parse_signature(who)?;
            let seconds = who
                .rsplit(' ')
                .nth(1)
                .ok_or_else(bad)?
                .parse()
                .map_err(|_| bad())?;
            if (old.is_zero() && new.is_zero()) || message.chars().any(char::is_control) {
                return Err(bad());
            }
            Ok(Entry {
                old,
                new,
                seconds,
                message,
                raw,
            })
        })
        .collect()
}

impl Repository {
    /// Newest first, including deletion records and same-ID checkouts. Native
    /// Git can omit the tab when an update has no descriptive message.
    pub fn reflog(&self, spec: &str) -> io::Result<String> {
        use std::fmt::Write;
        let data = read_log(self, &log_name(spec)?)?;
        let mut out = String::new();
        for (i, entry) in parse(self.hash_kind(), &data)?.iter().rev().enumerate() {
            writeln!(out, "{} {spec}@{{{i}}}: {}", entry.new, entry.message).unwrap();
        }
        Ok(out)
    }

    pub(crate) fn reflog_ids(&self, name: &str) -> io::Result<Vec<ObjectId>> {
        validate(name)?;
        let data = read_log(self, name)?;
        Ok(parse(self.hash_kind(), &data)?
            .iter()
            .flat_map(|e| [e.old, e.new])
            .filter(|id| !id.is_zero())
            .collect())
    }

    pub(super) fn reflog_revision(&self, spec: &str, suffix: &str) -> io::Result<ObjectId> {
        let bad = || invalid("expected HEAD@{n} or branch@{n} with a numeric index");
        let index = suffix
            .strip_suffix('}')
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(bad)?;
        let name = branch_log(self, spec)?;
        let current = self.resolve_ref(&name)?;
        let tip = current.id.ok_or_else(|| invalid("missing reflog ref"))?;
        let data = read_log(self, &name)?;
        if self.reftable()? {
            check_unlocked(self, "reftable/tables.list")?;
        } else {
            check_unlocked(self, &format!("logs/{name}"))?;
            for link in &current.chain {
                check_unlocked(self, link)?;
            }
        }
        if self.resolve_ref(&name)? != current {
            return Err(changed());
        }
        let entries = parse(self.hash_kind(), &data)?;
        // Git uses the live value at zero (even after expiring every entry),
        // and can reach one step before the oldest retained movement.
        let id = if index == 0 {
            tip
        } else if index == entries.len() {
            entries[0].old
        } else {
            entries
                .iter()
                .rev()
                .nth(index)
                .map_or_else(|| self.hash_kind().zero(), |e| e.new)
        };
        if id.is_zero() {
            return Err(invalid(format!("no value for {spec}@{{{index}}}")));
        }
        Ok(id)
    }
}
