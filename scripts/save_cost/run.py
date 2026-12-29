"""Isolated, paired CLI benchmark. Use a fresh output path for each run."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def environment(home):
    env = {
        "HOME": str(home),
        "TMPDIR": str(home),
        "PATH": os.environ["PATH"],
        "LC_ALL": "C",
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_ATTR_NOSYSTEM": "1",
        "GIT_INDEX_VERSION": "2",
    }
    for role in ["AUTHOR", "COMMITTER"]:
        for field, value in [
            ("NAME", "Test"),
            ("EMAIL", "test@example.org"),
            ("DATE", "@1700000000 +0000"),
        ]:
            env[f"GIT_{role}_{field}"] = value
    return env


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def work_manifest(root):
    """Hash every path, executable bit and byte, not just the selected paths."""
    manifest = hashlib.sha256()
    count = 0
    pending = [(os.fspath(root), b"")]
    while pending:
        directory, prefix = pending.pop()
        with os.scandir(directory) as entries:
            for item in sorted(entries, key=lambda entry: entry.name):
                if not prefix and item.name in (".git", ".cogit"):
                    continue
                name = prefix + os.fsencode(item.name)
                if item.is_dir(follow_symlinks=False):
                    pending.append((item.path, name + b"/"))
                    continue
                assert item.is_file(follow_symlinks=False), name
                mode = item.stat(follow_symlinks=False).st_mode & 0o111
                with open(item.path, "rb") as file:
                    content = hashlib.sha256(file.read()).digest()
                manifest.update(name + b"\0" + bytes([mode]) + content)
                count += 1
    return {"files": count, "sha256": manifest.hexdigest()}


def tree_state(root):
    return {
        str(f.relative_to(root)): (f.stat().st_mode, digest(f))
        for f in root.rglob("*")
        if f.is_file()
    }


class Fixture:
    def __init__(self, home, exe):
        self.home = home
        self.work = home / "w"
        self.work.mkdir()
        self.meta = self.work / ".cogit"
        self.env = environment(home)
        self.cmd("git", "init", "-q", "-b", "main")
        self.untouched = tree_state(self.work / ".git")
        self.cmd(exe, "init")

    def cmd(self, *args, env=None, **kw):
        result = subprocess.run(
            args,
            cwd=self.work,
            env=env or self.env,
            check=True,
            capture_output=True,
            **kw,
        )
        return result.stdout.strip()

    def git(self, *args, **kw):
        return self.cmd("git", "--git-dir=.cogit", "--work-tree=.", *args, **kw)

    def seed(self, n, shape):
        def name(i):
            group = f"d{i // 100:05}"
            if shape == "wide":
                return f"f{i:06}"
            if shape == "deep":
                group += "/sub" * 18
            return f"{group}/f{i:06}"

        self.paths = [name(i) for i in range(n)]
        for i, rel in enumerate(self.paths):
            dst = self.work / rel
            if i % 100 == 0:
                dst.parent.mkdir(exist_ok=True, parents=True)
            text = f"value {i % 100 if shape == 'shared' else i:06}\n".encode()
            if i == n - 1 and shape == "large":
                text += b"x" * (32 * 1024 * 1024)
            dst.write_bytes(text)
        self.git(
            "update-index",
            "--add",
            "--stdin",
            input=("\n".join(self.paths) + "\n").encode(),
        )
        tree = self.git("write-tree")
        self.base = self.git("commit-tree", tree, "-m", "base")
        self.git("update-ref", "HEAD", self.base)
        self.index = (self.meta / "index").read_bytes()
        self.head = self.meta / "refs/heads/main"
        self.cmd("git", "init", "-q", "--bare", self.home / "oracle")

    def modify(self, k, shape):
        # Spread multiple changes across independent directories.
        self.changed = [self.paths[i * len(self.paths) // k] for i in range(k)]
        for rel in self.changed:
            (self.work / rel).write_bytes(b"edited\0" + rel.encode())
        self.selected = (
            self.changed if 0 < k < len(self.paths) else ([] if k else self.paths[:1])
        )
        oracle = dict(
            self.env, GIT_ALTERNATE_OBJECT_DIRECTORIES=str(self.meta / "objects")
        )

        def git(*args, **kw):
            return self.cmd(
                "git",
                "--git-dir",
                self.home / "oracle",
                "--work-tree=.",
                *args,
                env=oracle,
                **kw,
            )

        git("read-tree", self.base)
        if k:
            git(
                "update-index",
                "--stdin",
                input=("\n".join(self.changed) + "\n").encode(),
            )
        self.tree = git("write-tree")
        self.expected = git("commit-tree", self.tree, "-p", self.base, "-m", "measure")
        self.entries = git("ls-files", "--stage", "-z")
        # Oracle writes into its own directory, never pre-populating measured objects.
        self.outputs = [
            self.meta / p.relative_to(self.home / "oracle")
            for p in (self.home / "oracle/objects").glob("??/*")
            if len(p.name) == 38
        ]
        assert all(not p.exists() for p in self.outputs)
        # Materialize the expected worktree from Git, not from the CLI files.
        checkout = self.home / "native-checkout"
        checkout.mkdir()
        git("checkout-index", "--all", f"--prefix={checkout}/")
        self.native = work_manifest(checkout)
        assert self.native["files"] == len(self.paths)
        assert work_manifest(self.work) == self.native

    def check_reset(self, changed):
        observed = work_manifest(self.work)
        assert observed == self.native, (observed, self.native)
        if changed:
            assert self.head.read_bytes().strip() == self.expected
            assert self.git("rev-parse", "HEAD^{tree}") == self.tree
            assert self.git("ls-files", "--stage", "-z") == self.entries
            assert all(p.is_file() for p in self.outputs)
            # Restore only generated trial data inside this disposable repository.
            self.head.write_bytes(self.base + b"\n")
            (self.meta / "index").write_bytes(self.index)
            for p in self.outputs:
                p.unlink()
            for p in self.meta.glob("operation-*"):
                p.unlink()
            (self.meta / "operations").unlink()
        else:
            assert self.head.read_bytes().strip() == self.base
            assert (self.meta / "index").read_bytes() == self.index
            assert not (self.meta / "operations").exists()
        assert not (self.meta / "worktree-recovery").exists()
        assert self.untouched == tree_state(self.work / ".git")
        return observed


def measure(f, exe, args, env=None):
    # Output is bounded: one ID and a single counter line. Keep Python setup,
    # Git oracles, fixture reset and verification outside the timing interval.
    start = time.perf_counter_ns()
    with subprocess.Popen(
        [exe, *args],
        cwd=f.work,
        env=env or f.env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as p:
        _, status, usage = os.wait4(p.pid, 0)
        stop = time.perf_counter_ns()
        p.returncode = os.waitstatus_to_exitcode(status)
        out, err = p.stdout.read(), p.stderr.read()
    row = {
        "wall_ns": stop - start,
        "cpu_ns": round((usage.ru_utime + usage.ru_stime) * 1e9),
        "rss_bytes": usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024),
        "in_blocks": usage.ru_inblock,
        "out_blocks": usage.ru_oublock,
        "code": p.returncode,
    }
    for line in err.decode().splitlines():
        if line.startswith("COGIT_PROBE "):
            row["probe"] = json.loads(line[12:])
        else:
            row["diagnostic"] = line
    return row, out.strip()


def semantics(home, exe, log):
    f = Fixture(home, exe)

    def state():
        return {
            "head": f.git("rev-parse", "HEAD").decode(),
            "tree": f.git("ls-tree", "-r", "HEAD").decode(),
            "index": f.git("ls-files", "--stage").decode(),
            "files": {p: f.git("hash-object", p).decode() for p in ["a", "b"]},
        }

    for p in ["a", "b"]:
        (f.work / p).write_text(p)
    f.cmd(exe, "track", "a", "b")
    f.cmd(exe, "save", "initial")
    (f.work / "a").write_text("picked")
    f.cmd(exe, "pick", "a")
    (f.work / "a").write_text("later")
    (f.work / "b").write_text("second")
    for args in [
        ["save", "selected", "b"],
        ["commit", "only-pick"],
        ["save", "selected", "b"],
        ["save", "all"],
    ]:
        before = state()
        row, out = measure(f, exe, args)
        after = state()
        print(
            json.dumps({"args": args, "before": before, "after": after, "result": row}),
            file=log,
            flush=True,
        )
        assert before["files"] == after["files"]
        if row["code"]:
            assert before == after and "cannot mix" in row["diagnostic"]
        else:
            assert out.decode() == after["head"]
            assert f.git("rev-parse", "HEAD^").decode() == before["head"]
            if args[0] == "commit":
                assert (
                    f.git("show", "HEAD:a") == b"picked"
                    and f.git("show", "HEAD:b") == b"b"
                )
            if args[-1] == "b":
                assert (
                    f.git("show", "HEAD:a") == b"picked"
                    and f.git("show", "HEAD:b") == b"second"
                )
            if args[-1] == "all":
                assert f.git("show", "HEAD:a") == b"later"
        assert f.untouched == tree_state(f.work / ".git")


def trial(home, binaries, n, k, shape, repeats, log):
    if shutil.disk_usage(home).free < 4 * 1024**3:
        raise RuntimeError("insufficient space")
    f = Fixture(home, binaries[0])
    f.seed(n, shape)
    f.modify(k, shape)
    for i in range(repeats):
        order = binaries if i % 2 == 0 else binaries[::-1]
        for exe in order:
            row, out = measure(f, exe, ["save", "measure", *f.selected])
            row.update(
                binary=exe.name,
                n=n,
                k=k,
                shape=shape,
                iteration=i,
                position=order.index(exe),
                expected=(f.expected if k else f.base).decode(),
                tree=f.tree.decode(),
                new_objects=len(f.outputs) if k else 0,
            )
            if k:
                assert row["code"] == 0 and out == f.expected, (row, out)
            else:
                assert row["code"] and "no tracked changes" in row["diagnostic"], row
            row["native_worktree"] = f.native
            row["observed_worktree"] = f.check_reset(k)
            print(json.dumps(row), file=log, flush=True)
            print(
                n,
                k,
                shape,
                i,
                exe.name,
                round(row["wall_ns"] / 1e6, 2),
                "ms",
                flush=True,
            )


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--case", action="append", help="N:K:shape:repeats or semantics")
    p.add_argument("binary", nargs="+", type=Path)
    args = p.parse_args()
    binaries = [path.resolve(strict=True) for path in args.binary]
    with args.out.open("x") as log:
        for case in args.case:
            with tempfile.TemporaryDirectory(prefix="save-cost-") as d:
                if case == "semantics":
                    semantics(Path(d), binaries[0], log)
                else:
                    n, k, shape, repeats = case.split(":")
                    trial(Path(d), binaries, int(n), int(k), shape, int(repeats), log)
            assert not Path(d).exists()
            print(case, "cleaned", flush=True)


if __name__ == "__main__":
    main()
