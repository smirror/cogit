"""Compare loose vs packed refs in a disposable cogit repo; Git is the oracle."""

import argparse
import json
import os
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def run(exe, count):
    with tempfile.TemporaryDirectory(prefix="refs-lab-") as tmp:
        root = Path(tmp)
        home = root / "home"
        home.mkdir()
        env = {
            "PATH": os.environ["PATH"],
            "HOME": str(home),
            "GIT_CONFIG_NOSYSTEM": "1",
            "LC_ALL": "C",
        }
        for role in ("AUTHOR", "COMMITTER"):
            env[f"GIT_{role}_NAME"] = "Lab"
            env[f"GIT_{role}_EMAIL"] = "lab@example.org"
            env[f"GIT_{role}_DATE"] = "2000-01-01T00:00:00Z"

        def cli(*args):
            return subprocess.check_output([exe, *args], cwd=root, env=env)

        def git(*args):
            return subprocess.check_output(
                ["git", "--git-dir=.cogit", "--work-tree=.", *args], cwd=root, env=env
            )

        def sample(label, *args, repeats=7):
            wall, rss = [], []
            for _ in range(repeats):
                start = time.perf_counter_ns()
                with subprocess.Popen(
                    [exe, *args], cwd=root, env=env, stdout=subprocess.DEVNULL
                ) as proc:
                    _, status, usage = os.wait4(proc.pid, 0)
                    proc.returncode = os.waitstatus_to_exitcode(status)
                    if proc.returncode:
                        raise subprocess.CalledProcessError(proc.returncode, proc.args)
                wall.append((time.perf_counter_ns() - start) / 1e6)
                rss.append(usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024))
            print(
                json.dumps(
                    {
                        "refs": count,
                        "case": label,
                        "ms": wall,
                        "rss_bytes": rss,
                        "median_ms": statistics.median(wall[1:] or wall),
                        "median_rss": statistics.median(rss[1:] or rss),
                    }
                )
            )

        cli("init")
        (root / "a").write_bytes(b"content\n")
        cli("track", "a")
        cli("save", "root")
        cli("tag", "-a", "release", "-m", "first")
        meta = root / ".cogit"
        heads = meta / "refs/heads"
        tip = (heads / "main").read_bytes()
        # Construct just the storage fixture, not thousands of cursor entries.
        for n in range(count - 2):
            (heads / f"topic-{n:04}").write_bytes(tip)
        refs = git("show-ref", "-d")
        assert cli("cat-file", "-p", "release") == git("cat-file", "-p", "release")
        assert cli("reflog") == git("reflog", "--format=%H %gD: %gs", "HEAD")
        sample("loose lookup", "rev", "refs/heads/main")
        sample("loose list", "branch")
        sample("pack", "pack-refs", "--all", repeats=1)
        assert refs == git("show-ref", "-d")
        assert cli("rev", "release^{}") == tip
        assert not list(heads.iterdir())
        sample("packed lookup", "rev", "refs/heads/main")
        sample("packed list", "branch")
        print(
            json.dumps(
                {
                    "refs": count,
                    "loose_bytes": count * len(tip),
                    "packed_bytes": (meta / "packed-refs").stat().st_size,
                    "head_log_bytes": (meta / "logs/HEAD").stat().st_size,
                    "tag_object_payload": len(cli("cat-file", "-p", "release")),
                }
            )
        )
    assert not root.exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    for size in (100, 1000):
        run(binary, size)
