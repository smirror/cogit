"""Build a separate CLI with counters; do not add hooks to the shipped binary."""

import argparse
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def inject(src):
    def replace(name, old, new):
        path = src / (name + ".rs")
        text = path.read_text()
        if text.count(old) != 1:
            raise ValueError(f"probe site changed: {name} {old!r}")
        path.write_text(text.replace(old, new))

    def before(name, old, statement):
        replace(name, old, statement + "\n" + old)

    def after(name, old, statement):
        replace(name, old, old + "\n" + statement)

    shutil.copyfile(Path(__file__).with_name("probe.rs"), src / "probe.rs")
    before("lib", "pub mod branch;", "pub mod probe;")
    replace(
        "main",
        "fn main() -> ExitCode {",
        """fn main() -> ExitCode {
    cogit::probe::mark("start"); let _report = cogit::probe::Report;""",
    )
    if "Command::Context =>" in (src / "main.rs").read_text():
        # Stop at the handoff between operation history and working changes.
        if "let status = cmd::daily::status(false)?;" in (src / "main.rs").read_text():
            before(
                "main",
                "let status = cmd::daily::status(false)?;",
                'cogit::probe::gate("context");',
            )
        else:
            before(
                "workspace/operations",
                "let status = changes(repo)?;",
                'crate::probe::gate("context");',
            )
    before(
        "refs",
        "let mut chain = vec![name.to_owned()];",
        'if name == "HEAD" { crate::probe::mark("head_start"); }',
    )
    before(
        "workspace",
        "flock(&dir, FlockOperation::NonBlockingLockExclusive)",
        "let request=crate::probe::request();",
    )
    replace(
        "workspace",
        "flock(&dir, FlockOperation::NonBlockingLockExclusive)",
        "flock(&dir, FlockOperation::NonBlockingLockExclusive).inspect_err(|_|crate::probe::refused(request))",
    )
    workspace = (src / "workspace.rs").read_text()
    if "pub struct Guard(File);" in workspace:
        # Keep the workspace's explicit unlock, including on early returns.
        replace("workspace", "pub struct Guard(File);", "pub struct Guard(File, u64);")
        replace(
            "workspace", "Guard(dir);", "Guard(dir, crate::probe::acquired(request));"
        )
        after(
            "workspace",
            "let _ = flock(&self.0, FlockOperation::Unlock);",
            "crate::probe::released(self.1);",
        )
    else:
        replace(
            "workspace",
            "if !recovering {",
            "let acquired=crate::probe::acquired(request); if !recovering {",
        )
        replace(
            "workspace",
            "recovering: bool) -> io::Result<File>",
            "recovering: bool) -> io::Result<crate::probe::Guard>",
        )
        # Newer workspaces pass the lock through helpers before storing it.
        if "fn guard_inner(" in workspace:
            for site in [
                "fn merge_guard(repo: &Repository) -> io::Result<File>",
                "resuming: Option<&str>) -> io::Result<File>",
                "fn guarded(repo: &'a Repository, guard: File)",
                "fn into_merge_guard(self) -> File",
            ]:
                replace("workspace", site, site.replace("File", "crate::probe::Guard"))
        replace("workspace", "Ok(dir)", "Ok(crate::probe::Guard(dir,acquired))")
        replace("workspace", "_guard: File,", "_guard: crate::probe::Guard,")
    # Count verified loose reads before decoding, not at the pack fallback.
    store = (src / "object/store.rs").read_text()
    if "fn read_loose_raw(" in store:
        loose_site = "crate::pack::split_raw(&raw)?;"
        for cache in [", &self.packs", ", &self.midx", ""]:
            packed = f"crate::pack::read(&self.root, object_id{cache})"
            if packed in store:
                break
        replace(
            "object/store",
            packed,
            packed + ".inspect(|raw| crate::probe::read(raw,*object_id,None))",
        )
    else:
        loose_site = "Object::decode(raw)"
    before(
        "object/store",
        loose_site,
        "crate::probe::read(&raw,*object_id,Some(compressed_size));",
    )
    before(
        "object/store",
        "let object_id = self.hash.digest(raw);"
        if "self.hash.digest(raw)" in store
        else "let object_id = digest(raw);",
        """if raw.starts_with(b"tree ") {crate::probe::add("tree_attempts",1);}
    if raw.starts_with(b"blob ") {crate::probe::add("blob_attempts",1);}""",
    )
    replace(
        "object/store",
        "Ok(()) => {}\n            Err(error) if error.kind() == ErrorKind::AlreadyExists",
        """Ok(()) => crate::probe::written(raw,fs::metadata(&path)?.len()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists""",
    )
    before(
        "work",
        "let blob = Blob::new(bytes);",
        'crate::probe::add("work_reads",1);crate::probe::add("work_bytes",bytes.len() as u64);',
    )
    if "impl Loaded {" in (src / "index.rs").read_text():
        # Count file payloads, not the standalone snapshots in journals.
        after(
            "index",
            "std::io::Read::read_to_end(&mut file, &mut bytes)?;",
            'crate::probe::add("index_read_bytes",bytes.len() as u64);',
        )
        before(
            "index",
            "self.file.write_all(bytes)?;",
            'crate::probe::add("index_write_bytes",bytes.len() as u64);',
        )
        # Shared-base traffic is a subset of the aggregate index counters.
        for insert, direction, site in [
            (after, "read", "file.read_to_end(&mut bytes)?;"),
            (before, "write", "temp.write_all(&bytes)?;"),
        ]:
            insert(
                "index/split",
                site,
                f'crate::probe::add("index_{direction}_bytes",bytes.len() as u64);'
                f'crate::probe::add("shared_index_{direction}_bytes",bytes.len() as u64);',
            )
    else:
        replace(
            "index",
            "decode(&fs::read(path)?).map(Some)",
            '{let data=fs::read(path)?;crate::probe::add("index_read_bytes",data.len() as u64);decode(&data).map(Some)}',
        )
        replace(
            "index",
            "self.file.write_all(&encode(entries)?)?;",
            'let data=encode(entries)?;crate::probe::add("index_write_bytes",data.len() as u64);self.file.write_all(&data)?;',
        )
    if (src / "record.rs").exists():
        # One writer serves every record; attribute the bytes by file name.
        before(
            "record",
            "temp.write_all(bytes)?;",
            """if name == "worktree-recovery" {crate::probe::add("journal_bytes",bytes.len() as u64);}
    if name.starts_with("operation") {crate::probe::add("operation_bytes",bytes.len() as u64);}""",
        )
    else:
        before(
            "workspace",
            "temp.write_all(&bytes)?;",
            'crate::probe::add("journal_bytes",bytes.len() as u64);',
        )
        before(
            "workspace/operations",
            "temp.write_all(data)?;",
            'crate::probe::add("operation_bytes",data.len() as u64);',
        )
    if "fn plan_save(" in (src / "stage.rs").read_text():
        before(
            "stage", "let legacy = index_only", 'crate::probe::mark("select_start");'
        )
        before(
            "stage", "let tree = verified.write(", 'crate::probe::mark("trees_start");'
        )
    else:
        before(
            "cmd/daily",
            "let (entries, next) = if legacy {",
            'cogit::probe::mark("select_start");',
        )
        before(
            "cmd/daily",
            "let tree = snapshot::write_tree(&repo, &entries)?;",
            'cogit::probe::mark("trees_start");',
        )
    before(
        "cmd/daily",
        "let id = commit_tree::create(",
        'cogit::probe::mark("commit_start");',
    )
    before(
        "workspace/operations",
        "            publish()?;",
        'crate::probe::gate("after-index");',
    )
    before(
        "workspace/operations",
        "            self.operation()?.finish(repo)?;",
        'crate::probe::gate("after-ref");',
    )
    before(
        "workspace/operations",
        "            self.write_files(repo)?;",
        'crate::probe::gate("journal");',
    )
    before(
        "workspace/operations",
        "        self.persist(repo)?;",
        'crate::probe::gate("locked");',
    )
    if "prepare_and_save(" in (src / "workspace.rs").read_text():
        before(
            "workspace",
            "let ws = Self::begin(repo)?;",
            'crate::probe::gate("prepared");crate::probe::mark("reacquire");',
        )
        before(
            "workspace", "ws.save(id, next)?;", 'crate::probe::mark("publish_start");'
        )
    else:
        before(
            "cmd/daily",
            "ws.save(id, next)?;",
            'cogit::probe::gate("prepared");cogit::probe::mark("publish_start");',
        )


def build(source, output):
    with tempfile.TemporaryDirectory(prefix="save-probe-") as tmp:
        dest = Path(tmp)
        for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]:
            shutil.copyfile(source / name, dest / name)
        shutil.copytree(source / "src", dest / "src")
        inject(dest / "src")
        subprocess.run(
            [
                "cargo",
                "build",
                "--locked",
                "--offline",
                "--release",
                "--target-dir",
                str(dest / "target"),
            ],
            cwd=dest,
            check=True,
        )
        shutil.copy2(dest / "target/release/cogit", output)
    assert not dest.exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--source", type=Path, default=ROOT)
    args = parser.parse_args()
    build(args.source, args.output)
