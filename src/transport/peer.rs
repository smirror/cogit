//! Trusted, local, bare Git fixtures only. No URL dispatch or shell.
use crate::index::invalid;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

pub(super) struct Peer(pub PathBuf);

fn git() -> Command {
    // Neither Git environment overrides nor a user's default remotes should
    // redirect this experiment. The peer's own config and hooks must be trusted.
    let mut cmd = Command::new("git");
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    cmd
}

impl Peer {
    pub fn open(path: &Path) -> io::Result<Self> {
        if path.as_os_str().is_empty() || path.as_os_str().as_encoded_bytes().contains(&b':') {
            return Err(invalid("expected a local bare Git directory, not a URL"));
        }
        let root = path.canonicalize()?;
        if !root.join("HEAD").is_file()
            || !root.join("objects").is_dir()
            || root.join("objects/info/alternates").try_exists()?
        {
            return Err(invalid("expected a self-contained bare Git directory"));
        }
        // This checks server layout, not refs or objects: all transfer data
        // and capabilities come from the two Git services below.
        let status = git()
            .arg("--git-dir")
            .arg(&root)
            .args([
                "rev-parse",
                "--is-bare-repository",
                "--is-shallow-repository",
            ])
            .output()?;
        if !status.status.success() || status.stdout != b"true\nfalse\n" {
            return Err(invalid("expected a non-shallow bare Git repository"));
        }
        // Do not mistake an advertised tip for a complete history. A promisor
        // pack can survive removal of the config that created it.
        let config = git()
            .arg("--git-dir")
            .arg(&root)
            .args([
                "config",
                "--get-regexp",
                r"^(extensions\.partialclone|remote\..*\.(promisor|partialclonefilter))$",
            ])
            .stdout(Stdio::null())
            .status()?;
        if config.code() != Some(1) {
            return Err(invalid("cannot rule out a partial Git peer"));
        }
        let packs = root.join("objects/pack");
        if packs.try_exists()? {
            for entry in std::fs::read_dir(packs)? {
                if entry?.path().extension().is_some_and(|s| s == "promisor") {
                    return Err(invalid("partial Git peer"));
                }
            }
        }
        Ok(Self(root))
    }

    // receive-pack advertises resolved IDs, not whether a destination aliases
    // another branch. Check the peer's layout, including dangling symrefs,
    // before sending anything. Like all local labs this requires an idle peer.
    pub fn require_direct(&self, target: &str) -> io::Result<()> {
        let status = git()
            .arg("--git-dir")
            .arg(&self.0)
            .args(["symbolic-ref", "--quiet", "--no-recurse", target])
            .stdout(Stdio::null())
            .status()?;
        if status.code() != Some(1) {
            return Err(invalid(
                "push requires a direct destination, not a symbolic branch",
            ));
        }
        Ok(())
    }

    pub fn connect(&self, service: &str) -> io::Result<Session> {
        let mut cmd = git();
        cmd.arg(service);
        if service == "upload-pack" {
            cmd.env("GIT_PROTOCOL", "version=2").arg("--strict");
        }
        let mut child = cmd
            .arg(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let out = child.stdin.take();
        let input = BufReader::new(child.stdout.take().unwrap());
        Ok(Session { child, input, out })
    }
}

pub(super) struct Session {
    child: Child,
    pub input: BufReader<ChildStdout>,
    out: Option<ChildStdin>,
}

impl Session {
    pub fn writer(&mut self) -> &mut ChildStdin {
        self.out.as_mut().unwrap()
    }

    pub fn close_write(&mut self) {
        self.out.take();
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.close_write();
        if self.input.read(&mut [0])? != 0 || !self.child.wait()?.success() {
            return Err(invalid("Git peer did not finish the protocol cleanly"));
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // A parser error can leave the other end blocked on either pipe.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
