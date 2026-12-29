"""Build a CPU/lock control from a clean revision or from the candidate sources."""

import argparse
import shutil
import subprocess
import tempfile
from pathlib import Path

from build_probe import ROOT, inject


def build(args):
    with tempfile.TemporaryDirectory(prefix="save-variant-") as d:
        source = Path(d)
        manifests = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]
        if args.ref:
            files = subprocess.check_output(
                [
                    "git",
                    "ls-tree",
                    "-r",
                    "--name-only",
                    args.ref,
                    "--",
                    "src",
                    *manifests,
                ],
                cwd=ROOT,
                text=True,
            )
            for f in files.splitlines():
                (source / f).parent.mkdir(exist_ok=True, parents=True)
                (source / f).write_bytes(
                    subprocess.check_output(
                        ["git", "show", args.ref + ":" + f], cwd=ROOT
                    )
                )
        else:
            for file in manifests:
                shutil.copyfile(ROOT / file, source / file)
            shutil.copytree(ROOT / "src", source / "src")
        if args.workers:
            path = source / "src/snapshot.rs"
            text = path.read_text()
            import re

            text, n = re.subn(
                r"const WORKERS: usize = \d+;",
                f"const WORKERS: usize = {args.workers};",
                text,
            )
            assert n == 1
            text, n = re.subn(r"if ids.len\(\) < [\d_]+", "if ids.len() < 2", text)
            assert n == 1
            path.write_text(text)
        if args.serialized:
            path = source / "src/workspace.rs"
            code = path.read_text()
            assert "if selected.is_empty()" in code
            path.write_text(
                code.replace(
                    "if selected.is_empty()", "if true || selected.is_empty()", 1
                )
            )
        if args.probe:
            inject(source / "src")
        subprocess.run(
            [
                "cargo",
                "build",
                "--offline",
                "--locked",
                "--release",
                "--target-dir",
                str(source / "target"),
            ],
            cwd=source,
            check=True,
        )
        shutil.copy2(source / "target/release/cogit", args.output)
    assert not source.exists()


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--ref")
    p.add_argument("--workers", type=int, choices=[1, 2, 4])
    p.add_argument("--serialized", action="store_true")
    p.add_argument("--probe", action="store_true")
    p.add_argument("output", type=Path)
    build(p.parse_args())
