"""Compare loose, cogit-packed and Git-packed SHA-1 blobs (macOS/Linux)."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
from statistics import median
import subprocess
import sys
import tempfile
import time


def measure(cmd, work, env, output, stdin=None):
    with output.open("wb") as out:
        start = time.perf_counter_ns()
        with subprocess.Popen(cmd, cwd=work, env=env, stdin=stdin, stdout=out) as child:
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
            elapsed = time.perf_counter_ns() - start
            if child.returncode:
                raise subprocess.CalledProcessError(child.returncode, cmd)
    return {
        "wall_ms": elapsed / 1e6,
        "cpu_ms": (usage.ru_utime + usage.ru_stime) * 1000,
        "rss_bytes": usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024),
        "in_blocks": usage.ru_inblock,
        "out_blocks": usage.ru_oublock,
    }


def lab(binary, home):
    env = {"HOME": str(home), "TMPDIR": str(home), "PATH": os.environ["PATH"],
           "LC_ALL": "C", "GIT_CONFIG_NOSYSTEM": "1", "GIT_ATTR_NOSYSTEM": "1"}
    git = ["git", "--git-dir=.cogit", "--work-tree=."]
    output = home / "out"
    cases = ["loose", "cogit", "git"]
    for case in cases:
        work = home / case
        work.mkdir()
        subprocess.check_output([binary, "init"], cwd=work, env=env)
    loose = home / "loose"
    objects = loose / ".cogit/objects"
    versions = {}
    base = hashlib.shake_256(b"cogit pack lab").digest(131072)
    for i in range(32):
        pos = 4000 * i + 71
        body = base[:pos] + bytes([i]) * 16 + base[pos + 16:]
        (loose / "input").write_bytes(body)
        oid = subprocess.check_output([binary, "hash-object", "-w", "input"],
                                      cwd=loose, env=env).decode().strip()
        versions[oid] = body
    files = {oid: objects / oid[:2] / oid[2:] for oid in versions}
    sizes = {"loose": sum(path.stat().st_size for path in files.values())}
    candidates = set(versions)
    # Git reads just the loose inputs; its output goes into a separate repository.
    names = home / "ids"
    names.write_text("".join(oid + "\n" for oid in versions))
    prefix = home / "git/.cogit/objects/pack/pack"
    with names.open("rb") as stdin:
        cost = measure([*git, "pack-objects", "--threads=1", "--delta-base-offset", prefix],
                       loose, env, output, stdin)
    print(json.dumps({"write": "git", **cost}))
    print(json.dumps({"write": "cogit", **measure([binary, "pack"], loose, env, output)}))
    assert all(path.is_file() for path in files.values())
    for path in (objects / "pack").iterdir():
        shutil.copyfile(path, home / "cogit/.cogit/objects/pack" / path.name)
    for case in ["cogit", "git"]:
        work = home / case
        (idx,) = (work / ".cogit/objects/pack").glob("*.idx")
        sizes[case] = idx.stat().st_size + idx.with_suffix(".pack").stat().st_size
        listing = subprocess.check_output([*git, "verify-pack", "-v", idx], cwd=work, env=env)
        actual = subprocess.check_output([binary, "verify-pack", "-v", idx], cwd=work, env=env)
        assert actual == listing, f"verify-pack differs for {case} pack"
        rows = [line.split() for line in actual.splitlines() if line.split()[0].decode() in versions]
        assert len(rows) == len(versions)
        assert sum(int(row[3]) for row in rows) + 12 + 20 == idx.with_suffix(".pack").stat().st_size
        deltas = {line.split()[0] for line in listing.decode().splitlines()
                  if len(line.split()) == 7 and line.split()[1] == "blob"}
        candidates.intersection_update(deltas)
        print(json.dumps({"case": case, "delta_count": len(deltas), "verified_rows": len(rows),
                          "max_depth": max((int(row[5]) for row in rows if len(row) == 7), default=0)}))
    oid = min(candidates)
    print(json.dumps({"bytes": sizes, "loose_read_bytes": files[oid].stat().st_size, "id": oid}))
    samples = {case: [] for case in cases}
    for iteration in range(8):
        for case in cases[:: -1 if iteration % 2 else 1]:
            row = measure([binary, "cat-file", "-p", oid], home / case, env, output)
            assert output.read_bytes() == versions[oid]
            if iteration:
                samples[case].append(row)
    for case, rows in samples.items():
        summary = {key: median(row[key] for row in rows) for key in rows[0]}
        print(json.dumps({"read": case, "median": summary, "samples": rows}))


def stop(signum, frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, stop)
    exe = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="cogit-pack-") as directory:
        lab(exe, Path(directory))
    assert not Path(directory).exists()
