"""Stop context at the handoff to status and run a genuine competing CLI."""

import argparse
import json
import subprocess
import tempfile
from pathlib import Path

from run import Fixture, measure, tree_state


def contest(exe, action, reproduce):
    with tempfile.TemporaryDirectory(prefix="context-race-") as tmp:
        f = Fixture(Path(tmp), exe)
        (f.work / "a").write_bytes(b"old")
        f.cmd(exe, "track", "a")
        f.cmd(exe, "save", "initial")
        f.cmd(exe, "branch", "other")
        if action == "save":
            (f.work / "a").write_bytes(b"edited")
        before = tree_state(f.work)
        expected = f.cmd(exe, "context")
        assert before == tree_state(f.work)
        args = ["save", "competing", "a"] if action == "save" else ["switch", "other"]
        with subprocess.Popen(
            [exe, "context"],
            env=dict(f.env, SAVE_COST_GATE="context"),
            cwd=f.work,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as view:
            try:
                assert view.stderr.readline() == b"READY context\n"
                row, _ = measure(f, exe, args)
                out, err = view.communicate(b"go\n", timeout=20)
            finally:
                if view.poll() is None:
                    view.kill()
                    view.wait()
        assert view.returncode == 0, err
        unchanged = tree_state(f.work) == before
        consistent = out.strip() == expected
        print(
            json.dumps(
                {
                    "writer": action,
                    "code": row["code"],
                    "unchanged": unchanged,
                    "view_matches_before": consistent,
                    "diagnostic": row.get("diagnostic"),
                }
            )
        )
        if reproduce:
            assert not row["code"] and not unchanged
            if action == "save":
                assert not consistent and b'"initial"' in out and b"(none)" in out
        else:
            assert (
                row["code"] and "busy" in row["diagnostic"] and unchanged and consistent
            )
            f.cmd(exe, *args)  # The guard has been released after rendering.
    assert not Path(tmp).exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--reproduce-old", action="store_true")
    args = parser.parse_args()
    for writer in ["save", "switch"]:
        contest(args.binary.resolve(), writer, args.reproduce_old)
