"""Measure the real diff CLI in disposable repositories (macOS/Linux)."""

import json
import os
from pathlib import Path
import signal
import statistics
import subprocess
import sys
import tempfile
import time


def measure(cmd, work, env, output):
    with output.open("wb") as out:
        start = time.perf_counter_ns()
        with subprocess.Popen(cmd, cwd=work, env=env, stdout=out) as child:
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
            elapsed = time.perf_counter_ns() - start
            if child.returncode:
                raise subprocess.CalledProcessError(child.returncode, cmd)
    rss = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
    return {
        "ms": elapsed / 1e6,
        "rss_bytes": rss,
        "in_blocks": usage.ru_inblock,
        "out_blocks": usage.ru_oublock,
        "stdout_bytes": output.stat().st_size,
    }


def experiment(exe, home, moves):
    work = home / ("moves" if moves else "lines")
    work.mkdir()
    env = {"HOME": str(home), "TMPDIR": str(home), "PATH": os.environ["PATH"], "LC_ALL": "C"}
    for role in ("AUTHOR", "COMMITTER"):
        env[f"GIT_{role}_NAME"] = "Test"
        env[f"GIT_{role}_EMAIL"] = "test@example.org"
        env[f"GIT_{role}_DATE"] = "@1700000000 +0000"

    def setup(*args):
        subprocess.run([exe, *args], cwd=work, env=env, check=True, stdout=subprocess.DEVNULL)

    setup("init")
    if moves:
        for i in range(32):
            (work / f"old{i:02}").write_bytes(b"".join(f"{i:02} row {j:03}\n".encode() for j in range(100)))
    else:
        rows = [f"line {i:05}\n".encode() for i in range(20_000)]
        (work / "file").write_bytes(b"".join(rows))
    setup("track", "-A")
    setup("save", "base")
    if moves:
        for i in range(32):
            dest = work / f"new{i:02}"
            (work / f"old{i:02}").rename(dest)
            if i >= 16:
                dest.write_bytes(dest.read_bytes().replace(b"row 050", b"row 500"))
        setup("add", "-A")
        cases = [("names", []), ("moves", ["-M"])]
        common = ["--cached", "--name-status"]
    else:
        for i in range(500, len(rows), 1000):
            rows[i] = rows[i].replace(b"line", b"edit")
        (work / "file").write_bytes(b"".join(rows))
        cases = [(algo, ["--algorithm", algo]) for algo in ("myers", "patience")]
        common = []

    output = home / "stdout"
    runs = {name: [] for name, _ in cases}
    for iteration in range(6):
        for name, flags in cases[:: -1 if iteration % 2 else 1]:
            sample = measure([exe, "diff", *common, *flags], work, env, output)
            patch = output.read_bytes()
            if moves:
                assert patch.count(b"R100\t") == patch.count(b"R099\t") == (16 if flags else 0)
                assert patch.count(b"\n") == (32 if flags else 64)
            else:
                assert patch.count(b"\n-line ") == patch.count(b"\n+edit ") == 20
            if iteration:
                runs[name].append(sample)
    for name, samples in runs.items():
        median = {k: statistics.median(s[k] for s in samples) for k in samples[0]}
        print(json.dumps({"case": name, "median": median, "samples": samples}))


def stop(signum, frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, stop)
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="cogit-diff-") as directory:
        for moves in (False, True):
            experiment(binary, Path(directory), moves)
    assert not Path(directory).exists()
