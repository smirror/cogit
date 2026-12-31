"""Check local documentation links and run walkthroughs with isolated Git configuration."""
from pathlib import Path
import os
import re
import shutil
import subprocess
import tempfile

from check_guides import check_guides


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


def check_curriculum():
    # A lab row pairs the course section (column 1) with its experiment (5).
    docs = root / 'docs'
    maps = ['curriculum.md', 'feature-map.md', 'lab-map.md']
    lessons = {root / 'README.md', *docs.glob('*.md')} - {docs / name for name in maps}
    covered = set()
    topics = set()
    chapters = []
    for name in maps:
        for line in (docs / name).read_text(encoding='utf8').splitlines():
            if not line.startswith('| ['):
                continue
            cells = [part.strip() for part in line.split('|')[1:-1]]
            if len(cells) != 9 or not all(cells) or not re.search(r'\]\(\.\./src/[^)]+\.rs\)', cells[6]):
                raise SystemExit(f'Incomplete curriculum row in {name}: {line}')
            for column in ([0, 4] if name == 'lab-map.md' else [0]):
                link = re.search(r'\]\(([^)#]+\.md(?:#[^)]+)?)\)', cells[column])
                if not link or link[1] in topics:
                    raise SystemExit(f'Missing or repeated lesson in {name}: {cells[column]}')
                topics.add(link[1])
                covered.add((docs / link[1].partition('#')[0]).resolve())
            if name == 'lab-map.md':
                chapters.append(cells[0].split(']')[0].lstrip('['))
    course = (docs / 'course.md').read_text(encoding='utf8')
    if chapters != re.findall(r'^### (\d+\. .+)$', course, re.M):
        raise SystemExit('Lab map and numbered course chapters differ')
    if covered != lessons:
        raise SystemExit(f'Check curriculum coverage: {sorted(lessons ^ covered)}')
    print(f'Curriculum: {len(covered)} pages, {len(chapters)} numbered chapters PASS')


check_links()
check_curriculum()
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
        test "${PWD%/*}" = "$TMPDIR"
        test "$(cat hello.txt)" = Hello
        test "$(cogit status)" = ' A hello.txt'
        test "$(wc -l < greeting.txt)" -eq 2
        test "$(git --git-dir=.cogit rev-list --count HEAD)" = 2
    '''], cwd=home, env=env, check=True)
    print("Quick start and local history: PASS")
    # The alternative in Everyday commands starts at the first save, not the move.
    subprocess.run(["bash", "-eu", "-c", quick + r'''
        test "${PWD%/*}" = "$TMPDIR"
        printf 'Hello again\n' > hello.txt
        printf 'Not tracked\n' > neighbor
        cogit save "Update greeting"
        g() { git --git-dir=.cogit --work-tree=. "$@"; }
        test "$(g log -1 --format=%s)" = 'Update greeting'
        test "$(g show HEAD^:hello.txt)" = Hello
        test "$(g show HEAD:hello.txt)" = 'Hello again'
        test "$(g ls-tree --name-only HEAD)" = hello.txt
        g log --oneline -2
        g show HEAD:hello.txt
        cogit track .
        printf 'Created later\n' > later
        test "$(cogit ls-files)" = "$(printf 'hello.txt\nneighbor')"
    '''], cwd=home, env=env, check=True)
    print('Update greeting: PASS (current bytes, untracked neighbor excluded, track . is not persistent)')
    check_guides(binary, zsh=shutil.which('zsh') is not None)
if home.exists():
    raise SystemExit("temporary HOME not cleaned")
print('PASS README practice directories and temporary HOME removed')
