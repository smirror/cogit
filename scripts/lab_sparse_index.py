"""Measure the physical reduction and the cost of a logical listing separately."""
import json
from pathlib import Path
from statistics import median
import sys
import tempfile
from time import perf_counter_ns

from save_cost.run import Fixture, tree_state


def run(f, exe):
    f.seed(200, 'normal')
    tree = f.git('rev-parse', 'HEAD^{tree}')
    logical = f.git('ls-files', '-sz')
    # Configure the Git oracle for this invocation only. Empty worktree
    # directories left by the transition must not force Git to expand them.
    (f.meta / 'info').mkdir(exist_ok=True)
    (f.meta / 'info/sparse-checkout').write_bytes(b'/*\n!/*/\n/d00000/\n')
    cone = ['-c', 'core.sparseCheckout=true', '-c', 'core.sparseCheckoutCone=true',
            '-c', 'index.sparse=true', '-c', 'sparse.expectFilesOutsideOfPatterns=true']
    for flag, expected in [('--no-sparse-index', 200), ('--sparse-index', 101)]:
        f.cmd(exe, 'sparse-checkout', 'set', flag, 'd00000')
        data = (f.meta / 'index').read_bytes()
        assert int.from_bytes(data[8:12], 'big') == expected
        assert not (f.work / 'd00001/f000100').exists()
        physical = f.cmd(exe, 'ls-files', '--sparse', '-sz')
        assert physical.count(b'\0') == expected
        if expected == 101:
            assert physical == f.git(*cone, 'ls-files', '--sparse', '-sz')
        times = []
        for _ in range(10):
            start = perf_counter_ns()
            listing = f.cmd(exe, 'ls-files', '-sz')
            times.append(perf_counter_ns() - start)
            assert listing == logical
        assert (f.meta / 'index').read_bytes() == data
        assert f.cmd(exe, 'write-tree') == tree
        print(json.dumps(dict(layout=flag, entries=expected, bytes=len(data),
                              median_ns=median(times[1:]), warm_ns=times[1:])))
    assert f.git(*cone, 'write-tree') == tree
    assert f.untouched == tree_state(f.work / '.git')


if __name__ == '__main__':
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='cogit-sdir-') as tmp:
        run(Fixture(Path(tmp), binary), binary)
    assert not Path(tmp).exists()
