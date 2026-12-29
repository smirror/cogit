"""Two independent CLI writers, simultaneous starts, no artificial lock pauses."""

import argparse
import json
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from run import Fixture, measure, tree_state


def unreachable(f):
    return {
        line.split()[-1]
        for line in f.git("fsck", "--unreachable", "--no-reflogs").splitlines()
        if line.startswith(b"unreachable ")
    }


def contest(binary, output):
    with tempfile.TemporaryDirectory(prefix="save-writers-") as tmp:
        f = Fixture(Path(tmp), binary)
        f.seed(10000, "normal")
        paths = f.paths[::5000]
        with ThreadPoolExecutor(max_workers=2) as pool:
            for i in range(6):
                before = {p: f.git("show", "HEAD:" + p) for p in paths}
                old = unreachable(f)
                start = threading.Barrier(2)

                def run(p, start=start, i=i):
                    start.wait(timeout=10)
                    row, out = measure(f, binary, ["save", f"round {i}", p])
                    return dict(row, path=p, oid=out.decode())

                edits = {p: f"edit {i} {p}".encode() for p in paths}
                for p, data in edits.items():
                    (f.work / p).write_bytes(data)
                results = list(pool.map(run, paths))
                successes = sum(not row["code"] for row in results)
                assert successes, results
                for row in results:
                    p = row["path"]
                    assert (f.work / p).read_bytes() == edits[p]
                    expected = before[p] if row["code"] else edits[p]
                    assert (
                        f.git("show", "HEAD:" + p) == f.git("show", ":" + p) == expected
                    )
                    if not row["code"]:
                        f.git("merge-base", "--is-ancestor", row["oid"], "HEAD")
                assert tree_state(f.work / ".git") == f.untouched
                print(
                    json.dumps(
                        {
                            "binary": binary.name,
                            "iteration": i,
                            "attempts": 2,
                            "successes": successes,
                            "refusals": 2 - successes,
                            "retries": 0,
                            "new_unreachable": len(unreachable(f) - old),
                            "results": results,
                        }
                    ),
                    file=output,
                    flush=True,
                )
        f.git("fsck", "--strict", "--full")
    assert not Path(tmp).exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, nargs="+")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    with args.out.open("x") as output:
        for binary in args.binary:
            contest(binary.resolve(), output)
            print(binary, "competing saves, index, files and fsck PASS")
