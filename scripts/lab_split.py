"""Stage one late edit with Git and cogit, starting from identical index bytes."""

import argparse
import json
import os
import signal
import tempfile
from pathlib import Path
from statistics import median

from save_cost.run import Fixture, measure


def lab(home, cogit):
    f = Fixture(home, cogit)
    names = [f"f{i:04}" for i in range(1000)]
    for name in names:
        path = f.work / name
        path.write_text(name)
        # Keep unchanged files outside Git's racy-timestamp window.
        os.utime(path, (1700000000, 1700000000))
    f.git("update-index", "--add", "--stdin", input="\n".join(names).encode() + b"\n")
    index = f.meta / "index"
    flat = index.read_bytes()
    f.cmd(cogit, "update-index", "--split-index")
    split = index.read_bytes()
    base = f.work / f.git("rev-parse", "--shared-index-path").decode()
    assert base.read_bytes() == flat

    # Prepare the edit and its blob once; use the full Git result as oracle.
    index.write_bytes(flat)
    (f.work / names[-1]).write_text("changed")
    f.git("add", names[-1])
    expected = f.git("ls-files", "--stage", "-z")
    cases = [(tool, layout) for tool in ("git", "cogit") for layout in ("flat", "split")]
    samples = {case: [] for case in cases}
    for i in range(7):
        for tool, layout in cases[:: -1 if i % 2 else 1]:
            index.write_bytes(split if layout == "split" else flat)
            exe = cogit if tool == "cogit" else "git"
            args = [] if tool == "cogit" else ["--git-dir=.cogit", "--work-tree=."]
            row, _ = measure(f, exe, [*args, "add", names[-1]])
            assert row["code"] == 0, row
            assert f.git("ls-files", "--stage", "-z") == expected
            assert f.cmd(cogit, "ls-files", "--stage", "-z") == expected
            shared = f.git("rev-parse", "--shared-index-path").decode()
            if layout == "split":
                assert f.work / shared == base
            else:
                assert not shared
            assert base.read_bytes() == flat
            row.update(tool=tool, layout=layout, iteration=i, index_bytes=index.stat().st_size)
            print(json.dumps(row))
            if i:
                samples[tool, layout].append(row)
            # Undo records are whole snapshots, separate from the index payload.
            for path in f.meta.glob("operation-*"):
                path.unlink()
            (f.meta / "operations").unlink(missing_ok=True)
    print(f"base: {len(flat)} bytes; fresh overlay: {len(split)} bytes")
    for case, rows in samples.items():
        ms = median(r["wall_ns"] for r in rows) / 1e6
        mib = median(r["rss_bytes"] for r in rows) / 2**20
        sizes = {r["index_bytes"] for r in rows}
        print(*case, f"{ms:.2f} ms, {mib:.2f} MiB peak RSS, {sorted(sizes)} index bytes")


def stop(signum, frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, stop)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="split-lab-") as tmp:
        lab(Path(tmp), binary)
    assert not Path(tmp).exists()
