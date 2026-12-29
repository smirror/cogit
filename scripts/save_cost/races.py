"""Force a second process into exact save windows of the diagnostic binaries."""

import argparse
import json
import os
import resource
import signal
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from run import Fixture, measure, tree_state


def loose(f):
    return {
        p.parent.name + p.name
        for p in (f.meta / "objects").glob("??/*")
        if len(p.name) == 38
    }


def state(f):
    return {
        p: (f.meta / p).read_bytes() if (f.meta / p).exists() else None
        for p in ["HEAD", "refs/heads/main", "refs/heads/side", "index", "operations"]
    } | {p: (f.work / p).read_bytes() for p in ["a", "b"]}


@contextmanager
def repository(exe):
    with tempfile.TemporaryDirectory(prefix="save-race-") as tmp:
        f = Fixture(Path(tmp), exe)
        for name in ["a", "b"]:
            (f.work / name).write_text(name)
        f.cmd(exe, "track", "a", "b")
        f.cmd(exe, "save", "root")
        f.cmd(exe, "branch", "side")
        (f.work / "a").write_text("selected")
        yield f
        assert tree_state(f.work / ".git") == f.untouched
        f.git("fsck", "--full", "--strict")
    assert not Path(tmp).exists()


@contextmanager
def paused(f, exe, gate):
    with subprocess.Popen(
        [exe, "save", "outer", "a"],
        cwd=f.work,
        env=dict(f.env, SAVE_COST_GATE=gate),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as p:
        try:
            line = p.stderr.readline()
            assert line == f"READY {gate}\n".encode(), line
            yield p
        finally:
            if p.returncode is None:
                p.kill()
                p.wait()


def race(exe, gate, action, original):
    with repository(exe) as f:
        before = loose(f)
        with paused(f, exe, gate) as outer:
            prepared = loose(f) - before
            blocked = original or gate == "locked"
            # Allow a clean switch, then restore the prepared bytes so only HEAD differs.
            if action == "switch":
                (f.work / "a").write_text("a")
            if action in ("save", "pick"):
                (f.work / "b").write_text("competing")
            args = {
                "save": ["save", "other", "b"],
                "pick": ["pick", "b"],
                "switch": ["switch", "side"],
            }[action]
            start = time.perf_counter_ns()
            other, _ = measure(f, exe, args)
            if action == "switch":
                (f.work / "a").write_text("selected")
            assert (other["code"] != 0) == blocked, (action, other)
            after_other = state(f)
            out, err = outer.communicate(b"go\n", timeout=30)
            assert (outer.returncode == 0) == blocked, (action, out, err)
            probe = json.loads(err.split(b"COGIT_PROBE ")[-1])
            delay = time.perf_counter_ns() - start
        if not blocked:
            assert after_other == state(f)
            assert b"changed during save" in err, err
        else:
            assert f.git("show", "HEAD:a") == b"selected"
        assert (f.work / "a").read_text() == "selected"
        if action != "switch":
            assert (f.work / "b").read_text() == "competing"
        unreachable = {
            line.split()[-1]
            for line in f.git("fsck", "--unreachable", "--no-reflogs")
            .decode()
            .splitlines()
            if line.startswith("unreachable ")
        }
        return {
            "binary": exe.name,
            "gate": gate,
            "action": action,
            "attempts": 2,
            "successes": 1,
            "refusals": 1,
            "retries": 0,
            "competitor": other,
            "outer_success": not outer.returncode,
            "outer": probe,
            "injected_interval_ns": delay,
            "prepared_objects": len(prepared),
            "unreferenced_preparation": len(prepared & unreachable),
        }


def invalidation(exe, change):
    with repository(exe) as f:
        before = loose(f)
        with paused(f, exe, "prepared") as p:
            if change == "edit":
                (f.work / "a").write_bytes(b"concurrent edit")
            elif change == "mode":
                (f.work / "a").chmod(0o755)
            elif change == "missing-index":
                (f.meta / "index").rename(f.meta / "backup")
            elif change == "ref-lock":
                (f.meta / "refs/heads/main.lock").write_text("other writer")
            elif change == "alias":
                f.git("symbolic-ref", "HEAD", "refs/heads/side")
            snapshot = state(f)
            _, err = p.communicate(b"go\n", timeout=30)
            assert (
                p.returncode
                and state(f) == snapshot
                and not (f.meta / "worktree-recovery").exists()
            ), err
            if change == "ref-lock":
                lock = f.meta / "refs/heads/main.lock"
                assert lock.read_text() == "other writer"
                lock.rename(f.home / "preserved-lock")
            if change == "missing-index":
                (f.meta / "backup").rename(f.meta / "index")
        return {
            "action": change,
            "error": err.splitlines()[0].decode(),
            "unpublished_objects": len(loose(f) - before),
        }


def interruption(exe, gate):
    with repository(exe) as f:
        before = state(f)
        with paused(f, exe, gate) as p:
            p.kill()
            p.wait()
        assert (f.meta / "worktree-recovery").exists()
        # We know the lock owner has terminated; preserve all its locks outside.
        for lock in f.meta.rglob("*.lock"):
            lock.rename(f.home / lock.name)
        (f.work / "a").write_text("later")
        f.cmd(exe, "recover")
        assert not (f.meta / "worktree-recovery").exists()
        assert (f.work / "a").read_text() == "later"
        if gate == "after-ref":
            assert f.git("show", "HEAD:a") == b"selected"
            f.cmd(exe, "undo")
            assert (f.work / "a").read_text() == "later"
        else:
            before["a"] = b"later"
            assert state(f) == before
        return {"action": "kill", "gate": gate, "recovered": True}


def space_limit(exe):
    with repository(exe) as f:
        # Limit just this child. An incompressible new blob exceeds the limit;
        # no disk-filling loop or changes to the parent shell are needed.
        def constrain():
            signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
            resource.setrlimit(resource.RLIMIT_FSIZE, (8192, 8192))

        (f.work / "a").write_bytes(os.urandom(65536))
        before = state(f)
        objects = loose(f)
        result = subprocess.run(
            [exe, "save", "limited", "a"],
            env=f.env,
            cwd=f.work,
            capture_output=True,
            preexec_fn=constrain,
            check=False,  # A file-size error is the expected outcome.
        )
        assert result.returncode != 0 and state(f) == before and loose(f) == objects, (
            result
        )
        assert not (f.meta / "worktree-recovery").exists()
        f.cmd(exe, "save", "retry", "a")
        assert f.git("rev-parse", "HEAD:a") == f.git("hash-object", "a")
        return {
            "action": "write limit",
            "diagnostic": result.stderr.splitlines()[0].decode(),
            "retry": True,
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    candidate = args.candidate.resolve()
    with args.out.open("x") as log:

        def report(row):
            print(json.dumps(row), file=log, flush=True)

        for exe in [args.base.resolve(), candidate]:
            for gate in ["prepared", "locked"]:
                for action in ["save", "pick", "switch"]:
                    report(race(exe, gate, action, exe != candidate))
        for action in ["edit", "mode", "missing-index", "ref-lock", "alias"]:
            report(invalidation(candidate, action))
        for gate in ["journal", "after-index", "after-ref"]:
            report(interruption(candidate, gate))
        report(space_limit(candidate))
    print("12 races, 5 invalidations, 3 crash recoveries and file size limit: PASS")
