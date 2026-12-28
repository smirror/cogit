"""Check local documentation links and run walkthroughs with isolated Git configuration."""
from pathlib import Path
import os
import re
import subprocess
import tempfile


root = Path(__file__).resolve().parent.parent


def examples(path, language):
    return re.findall(rf"^```{language}\n(.*?)^```$", path.read_text(encoding="utf8"), re.M | re.S)


def check_links():
    count = 0
    for path in [root / "README.md", root / "CHANGELOG.md", *sorted((root / "docs").glob("*.md"))]:
        for link in re.findall(r"\]\(([^)]+)\)", path.read_text(encoding="utf8")):
            if link.startswith(("http://", "https://")):
                continue
            name, _, anchor = link.partition("#")
            target = path.parent / name if name else path
            if not target.is_file():
                raise SystemExit(f"missing link in {path.name}: {link}")
            if anchor:
                titles = re.findall(r"^#+ (.+)$", target.read_text(encoding="utf8"), re.M)
                ids = {re.sub(r"[^\w -]", "", t.lower()).replace(" ", "-") for t in titles}
                if anchor not in ids:
                    raise SystemExit(f"missing anchor in {path.name}: {link}")
            count += 1
    print(f"Local links and anchors: {count} PASS")


check_links()
blocks = examples(root / "README.md", "sh")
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
    # The two examples above build the debug CLI. Also allow a release binary
    # to be checked without installing it in the user's PATH.
    binary = Path(os.environ.get("COGIT_TEST_BINARY", root / "target/debug/cogit")).resolve(strict=True)
    if binary.name != "cogit":
        raise SystemExit("expected a cogit executable")
    env["PATH"] = str(binary.parent) + os.pathsep + env["PATH"]
    install, quick, operations = examples(root / "README.md", "bash")
    if "cargo install --path . --root . --locked" not in install:
        raise SystemExit("check the installation example")
    subprocess.run(["bash", "-eu", "-c", quick + operations + '''
        test "$(cat hello.txt)" = Hello
        test "$(wc -l < greeting.txt)" -eq 2
        test "$(git --git-dir=.cogit rev-list --count HEAD)" = 2
    '''], cwd=home, env=env, check=True)
    print("Quick start and local history: PASS")
    steps = "repository objects staging status-diff commits history branches merge restore check"
    script = "\n".join(block for step in steps.split()
                       for block in examples(root / "docs" / f"{step}.md", "sh"))
    practice = home / "practice"
    practice.mkdir()
    subprocess.run(["bash", "-eu", "-o", "pipefail", "-c", script], cwd=practice, env=env, check=True)
    print(f"Feature guide sequence: {len(steps.split())} PASS ({binary})")
if home.exists():
    raise SystemExit("temporary HOME not cleaned")
