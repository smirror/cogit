"""Run the two README walkthroughs verbatim with isolated Git configuration."""
from pathlib import Path
import os
import re
import subprocess
import tempfile


root = Path(__file__).resolve().parent.parent
blocks = re.findall(r"^```sh\n(.*?)^```$", (root / "README.md").read_text(encoding="utf8"), re.M | re.S)
# The final block lists CI commands, including this script; don't recurse.
if len(blocks) != 3 or any("sandbox=$(mktemp -d)" not in block for block in blocks[:2]):
    raise SystemExit("README layout changed: check which examples should run")

with tempfile.TemporaryDirectory(prefix="cogit-readme-") as scratch:
    home = Path(scratch)
    tmp = home / "tmp"
    tmp.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(HOME=scratch, TMPDIR=str(tmp), LC_ALL="C", GIT_CONFIG_NOSYSTEM="1",
               GIT_ATTR_NOSYSTEM="1", GIT_INDEX_VERSION="2", XDG_CONFIG_HOME=scratch,
               GIT_AUTHOR_DATE="@1700000000 +0530", GIT_COMMITTER_DATE="@1700000060 -0330",
               CARGO_HOME=os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")),
               RUSTUP_HOME=os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
               CARGO_TARGET_DIR=str(root / "target"))
    for number, script in enumerate(blocks[:2], start=1):
        result = subprocess.run(["bash", "-ex", "-c", script], cwd=root, env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        print(result.stderr.decode(), end="")
        print(result.stdout.decode(), end="")
        result.check_returncode()
        paths = re.findall(rb"^\+ sandbox=(.+)$", result.stderr, re.M)
        if len(paths) != 1 or Path(os.fsdecode(paths[0])).exists():
            raise SystemExit("walkthrough sandbox not cleaned")
        lines = result.stdout.splitlines()
        if number == 1:
            for expected in [b"AM note", b" M note", b"+A", b"+B", b"-A"]:
                if expected not in lines:
                    raise SystemExit(f"missing output: {expected!r}")
            if not any(line.startswith(b"Fast-forward ") for line in lines):
                raise SystemExit("expected fast-forward")
        elif lines[-4:-2] != lines[-2:] or b"refs/heads/main\nblob\n6\nhello\n" not in result.stdout:
            raise SystemExit("plumbing example differs from Git")
        print(f"README example {number}: PASS (sandbox removed)")
if home.exists():
    raise SystemExit("temporary HOME not cleaned")
