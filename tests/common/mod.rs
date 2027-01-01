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

/// Command output as UTF-8, without the final newline.
#[allow(dead_code)] // Some suites compare only bytes.
pub fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap().trim_end().to_owned()
}

#[allow(dead_code)] // Some suites never need an independent Git reader.
pub fn git(s: &Sandbox, args: &[&str]) -> String {
    text(success(s.git().args(args)))
}

#[allow(dead_code)] // Most suites inspect the output through Git instead.
pub fn cogit(s: &Sandbox, args: &[&str]) -> String {
    text(success(s.cogit().args(args)))
}

/// A sandbox with an empty repository in the default format.
#[allow(dead_code)] // Format and discovery suites initialize explicitly.
pub fn init() -> Sandbox {
    let s = Sandbox::new();
    success(s.cogit().arg("init"));
    s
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

#[allow(dead_code)] // Only tests simulating interrupted publication need this.
pub fn interrupt_before_cursor(s: &Sandbox, before: &[u8], after: &[u8]) {
    let hash = cogit::repository::Repository::discover(&s.work)
        .unwrap()
        .hash_kind();
    let dir = s.work.join(".cogit");
    let cursor = dir.join("operations");
    let decode = |bytes: &[u8]| {
        serde_json::from_slice::<serde_json::Value>(&bytes[..bytes.len() - hash.len()]).unwrap()
    };
    let next = decode(after);
    let id = next["undo"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .as_str()
        .unwrap();
    // Reconstitute the workspace's crash point between publishing the ref
    // and publishing the cursor, using its own immutable operation record.
    let mut record = fs::read(dir.join(format!("operation-{id}"))).unwrap();
    let offset = record
        .windows(b"{\"action\":".len())
        .position(|w| w == b"{\"action\":")
        .unwrap();
    let mut details = decode(&record[offset..]);
    details["transition"] = serde_json::json!([decode(before), next]);
    record.truncate(offset);
    serde_json::to_writer(&mut record, &details).unwrap();
    record.extend(hash.digest(&record).as_bytes());
    fs::write(dir.join("worktree-recovery"), record).unwrap();
    fs::write(cursor, before).unwrap();
}
