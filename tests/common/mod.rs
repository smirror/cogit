use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use tempfile::TempDir;

/// All commands run in a fresh work tree, with no inherited Git configuration.
pub struct Sandbox {
    temp: TempDir,
    pub work: PathBuf,
}

impl Sandbox {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let work = temp.path().join("work");
        fs::create_dir(&work).unwrap();
        fs::create_dir(temp.path().join("home")).unwrap();
        Self { temp, work }
    }

    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(&self.work)
            .env_clear()
            .env("PATH", env::var_os("PATH").unwrap())
            .env("HOME", self.temp.path().join("home"))
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ATTR_NOSYSTEM", "1");
        for role in ["AUTHOR", "COMMITTER"] {
            cmd.env(format!("GIT_{role}_NAME"), "CoGit Test")
                .env(format!("GIT_{role}_EMAIL"), "test@example.com")
                .env(format!("GIT_{role}_DATE"), "2000-01-02T03:04:05+05:30");
        }
        cmd
    }

    pub fn cogit(&self) -> Command {
        self.command(env!("CARGO_BIN_EXE_cogit"))
    }

    #[allow(dead_code)] // CLI hash tests exercise the no-repository invocation.
    pub fn git_raw(&self) -> Command {
        self.command("git")
    }

    pub fn git(&self) -> Command {
        let mut cmd = self.command("git");
        cmd.arg("--git-dir")
            .arg(self.work.join(".cogit"))
            .arg("--work-tree")
            .arg(&self.work);
        cmd
    }
}

pub fn success(cmd: &mut Command) -> Vec<u8> {
    let output = cmd.output().unwrap();
    assert!(output.status.success(), "{cmd:?}: {output:?}");
    output.stdout
}

#[allow(dead_code)] // Only binary-object integration tests send bytes to stdin.
pub fn success_with_input(cmd: &mut Command, input: &[u8]) -> Vec<u8> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{cmd:?}: {output:?}");
    output.stdout
}

#[allow(dead_code)] // Failure assertions are used by the CLI integration suite.
pub fn failure(cmd: &mut Command) {
    let output = cmd.output().unwrap();
    assert!(!output.status.success(), "{cmd:?}: {output:?}");
    assert!(output.stdout.is_empty(), "{cmd:?}: {output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!error.is_empty() && !error.contains("panicked"), "{error}");
}
