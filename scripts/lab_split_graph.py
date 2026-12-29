"""Compare identical 40+1 history updates in two separate repositories."""
import json
from pathlib import Path
import shutil
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter_ns

from save_cost.run import environment


def run(home, exe):
    env = environment(home)
    source = home / 'seed'
    source.mkdir()

    def cmd(cwd, *args, data=None):
        return subprocess.run(args, check=True, env=env, cwd=cwd, input=data,
                              stdout=subprocess.PIPE).stdout.strip()

    git = ['git', '--git-dir=.cogit', '--work-tree=.']
    write = [exe, 'commit-graph', 'write', '--changed-paths']
    cmd(source, exe, 'init')
    parent = []
    for i in range(41):
        blob = cmd(source, *git, 'hash-object', '-w', '--stdin', data=str(i).encode())
        tree = cmd(source, *git, 'mktree', data=b'100644 blob ' + blob + b'\tfile\n')
        tip = cmd(source, *git, 'commit-tree', tree, *parent, '-m', str(i))
        cmd(source, *git, 'update-ref', 'HEAD', tip)
        parent = ['-p', tip]
        if i == 39:
            cmd(source, *write, '--split')
    # Ground truth: Git walk without any graph shortcuts.
    expected = cmd(source, *git, '-c', 'core.commitGraph=false', 'rev-list', 'HEAD').splitlines()
    assert len(expected) == 41
    query = [exe, 'log', '--oneline', '--', 'file']
    stale = cmd(source, *query)
    assert len(stale.splitlines()) == len(expected)
    assert all(oid.startswith(line.split()[0]) for oid, line in zip(expected, stale.splitlines()))
    times = {'--split': [], '--split=replace': []}
    for trial in range(6):
        for flag in list(times)[::1 if trial % 2 == 0 else -1]:
            cwd = home / f'{trial}{flag}'
            shutil.copytree(source, cwd)
            path = cwd / '.cogit/objects/info/commit-graphs'
            manifest = path / 'commit-graph-chain'
            old = manifest.read_text().splitlines()
            start = perf_counter_ns()
            cmd(cwd, *write, flag)
            elapsed = perf_counter_ns() - start
            times[flag].append(elapsed)
            active = manifest.read_text().splitlines()
            assert len(old) == 1 and len(active) == (2 if flag == '--split' else 1)
            assert flag != '--split' or active[:1] == old
            size = lambda oid: (path / f'graph-{oid}.graph').stat().st_size
            assert size(old[0]) > 0
            cmd(cwd, *git, 'commit-graph', 'verify')
            cmd(cwd, exe, 'commit-graph', 'verify', '--split')
            assert cmd(cwd, *query) == stale
            print(json.dumps(dict(trial=trial, mode=flag, elapsed_ns=elapsed,
                                  active_bytes=sum(map(size, active)), manifest_bytes=manifest.stat().st_size,
                                  new_layer_bytes=size(active[-1]))))
    print(json.dumps({flag: median(samples) for flag, samples in times.items()}))


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(prefix='cogit-layer-') as tmp:
        run(Path(tmp), Path(sys.argv[1]).resolve(strict=True))
    assert not Path(tmp).exists()
