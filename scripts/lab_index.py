"""Compare index hints (payload counters and elapsed time, not disk traffic)."""

import argparse
import json
import os
import statistics
import subprocess
import tempfile
import time
from pathlib import Path


def run(exe, count):
    with tempfile.TemporaryDirectory(prefix="index-lab-") as tmp:
        root = Path(tmp)
        env = {
            "PATH": os.environ["PATH"],
            "HOME": tmp,
            "GIT_CONFIG_NOSYSTEM": "1",
            "LC_ALL": "C",
        }

        def cli(*args):
            return subprocess.run(
                [exe, *args],
                cwd=root,
                check=True,
                env=env,
                capture_output=True,
                text=True,
            )

        def sample(name, *args):
            rows = []
            for _ in range(7):
                start = time.perf_counter_ns()
                result = cli(*args)
                rows.append(time.perf_counter_ns() - start)
            print(
                json.dumps(
                    {
                        "case": name,
                        "files": count,
                        "ns": rows,
                        "warm_median_ms": statistics.median(rows[1:]) / 1e6,
                        "counters": (result.stderr or result.stdout).strip(),
                    }
                )
            )

        cli("init")
        cli("config", "user.name", "Lab")
        cli("config", "user.email", "test@example.org")
        for n in range(count):
            f = root / f"d{n // 20}/file{n}"
            f.parent.mkdir(exist_ok=True)
            f.write_bytes(b"a" * 32768)
        cli("track", ".")
        cli("save", "initial")
        sample("hash", "update-index", "--stats")
        cli("update-index", "--refresh")
        # Exercise the non-racy branch deterministically in this static fixture.
        index = root / ".cogit/index"
        stamp = index.stat().st_mtime_ns + 2_000_000_000
        os.utime(index, ns=(stamp, stamp))
        sample("stat", "update-index", "--stats")
        start = time.perf_counter_ns()
        cold = cli("write-tree", "--stats")
        print(
            json.dumps(
                {
                    "case": "first tree",
                    "ns": time.perf_counter_ns() - start,
                    "counters": cold.stderr.strip(),
                    "index_size": index.stat().st_size,
                }
            )
        )
        sample("checked TREE", "write-tree", "--stats")
        expected = subprocess.check_output(
            ["git", "--git-dir=.cogit", "rev-parse", "HEAD^{tree}"],
            cwd=root,
            env=env,
            text=True,
        )
        assert expected == cold.stdout == cli("write-tree").stdout
    assert not root.exists()


def compare_versions(exe, count):
    """Same sorted names, IDs and stat bytes. Vary only physical framing."""
    with tempfile.TemporaryDirectory(prefix="index-v4-lab-") as tmp:
        root = Path(tmp)
        env = {"PATH": os.environ["PATH"], "HOME": tmp, "LC_ALL": "C",
               "GIT_CONFIG_NOSYSTEM": "1", "GIT_ATTR_NOSYSTEM": "1"}

        def cmd(*args, data=None):
            return subprocess.run(args, cwd=root, env=env, input=data,
                                  check=True, capture_output=True).stdout

        git = ["git", "--git-dir=.cogit", "--work-tree=."]
        cmd(exe, "init")
        oid = cmd(*git, "hash-object", "-w", "--stdin", data=b"body").strip()
        names = [b"x"] if count == 1 else [
            f"src/modules/section-{i // 100:02}/generated/record-{i:04}.rs".encode()
            for i in range(count)
        ]
        rows = b"".join(b"100644 " + oid + b"\t" + name + b"\0" for name in names)
        cmd(*git, "update-index", "-z", "--index-info", data=rows)
        path = root / ".cogit/index"
        listing = ["ls-files", "--stage", "-z"]
        expected = cmd(*git, *listing)
        for version, other in [(2, 4), (4, 2)]:
            change = ["update-index", f"--index-version={version}"]
            cmd(*git, *change)
            oracle = path.read_bytes()
            cmd(exe, "update-index", f"--index-version={other}")
            cmd(exe, *change)
            assert path.read_bytes() == oracle and cmd(*git, *listing) == expected
            times = []
            for _ in range(8):
                start = time.perf_counter_ns()
                result = cmd(exe, *listing)
                times.append(time.perf_counter_ns() - start)
                assert result == expected
            print(json.dumps({"case": "ls-files", "version": version, "files": count,
                              "bytes": len(oracle), "ns": times,
                              "warm_median_ms": statistics.median(times[1:]) / 1e6}))
    assert not root.exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    run(binary, 200)
    for count in (1, 1000):
        compare_versions(binary, count)
