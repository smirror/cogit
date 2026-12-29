"""Compare two root policies and measure GC only on private disposable copies."""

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

from lab_pack import measure, stop


def lab(exe, home):
    env = {"HOME": str(home), "TMPDIR": str(home), "PATH": os.environ["PATH"],
           "GIT_CONFIG_NOSYSTEM": "1", "GIT_ATTR_NOSYSTEM": "1", "LC_ALL": "C"}
    for role in ("AUTHOR", "COMMITTER"):
        env[f"GIT_{role}_NAME"] = "Lab"
        env[f"GIT_{role}_EMAIL"] = "lab@example.org"
        env[f"GIT_{role}_DATE"] = "2000-01-01T00:00:00Z"
    git = ["git", "--git-dir=.cogit", "--work-tree=."]
    base = home / "base"
    base.mkdir()

    def run(*args, work=base):
        return subprocess.check_output(args, cwd=work, env=env)

    def size(work):
        return sum(p.stat().st_size for p in (work / ".cogit/objects").rglob("*") if p.is_file())

    run(exe, "init")
    path = base / "a"
    path.write_bytes(b"base\n")
    run(exe, "track", "a")
    run(exe, "save", "root")
    private = b"not in any Git tree\n"
    path.write_bytes(private)
    shelf = run(exe, "hash-object", "a").strip()
    run(exe, "shelve")
    (base / "input").write_bytes(hashlib.shake_256(b"cogit gc").digest(65536))
    dead = run(exe, "hash-object", "-w", "input").strip()
    loose = size(base)
    run(exe, "pack")
    before = size(base)
    cases = {"git-fsck": [*git, "fsck", "--unreachable"], "preview": [exe, "gc"],
             "apply": [exe, "gc", "--apply"]}
    output = home / "out"
    samples = {key: [] for key in cases}
    for i in range(4):
        work = home / str(i)
        shutil.copytree(base, work)
        for key, cmd in cases.items():
            cost = measure(cmd, work, env, output)
            report = output.read_bytes()
            assert dead in report and (shelf in report) == (key == "git-fsck")
            if key != "apply":
                assert size(work) == before
            if i:
                samples[key].append(cost)
        after = size(work)
        assert after < before
        run(*git, "fsck", "--strict", work=work)
        assert run(*git, "cat-file", "-p", shelf, work=work) == private
        assert dead not in run(*git, "cat-file", "--batch-check", "--batch-all-objects", work=work)
        if not i:
            print(json.dumps({"loose_bytes": loose, "pack_plus_loose_bytes": before,
                              "retained_bytes": after, "reclaimed_bytes": before - after,
                              "before": run(*git, "count-objects", "-v").decode(),
                              "after": run(*git, "count-objects", "-v", work=work).decode()}))
        run(exe, "unshelve", work=work)
        assert (work / "a").read_bytes() == private
    for case, rows in samples.items():
        summary = {k: median(row[k] for row in rows) for k in rows[0]}
        print(json.dumps({"case": case, "median": summary, "samples": rows}))


if __name__ == "__main__":
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, stop)
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="cogit-gc-") as directory:
        lab(binary, Path(directory))
    assert not Path(directory).exists()
