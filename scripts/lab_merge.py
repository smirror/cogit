"""Compare refusal, a transactional line merge, and Git's tree-only oracle."""
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile
import time


def trial(binary, root, count, conflict):
    work = root / 'work'
    home = root / 'home'
    work.mkdir()
    home.mkdir()
    env = dict(PATH=os.environ['PATH'], HOME=str(home), GIT_CONFIG_NOSYSTEM='1', LC_ALL='C')
    for role in ('AUTHOR', 'COMMITTER'):
        env[f'GIT_{role}_NAME'] = 'Lab'
        env[f'GIT_{role}_EMAIL'] = 'lab@example.org'
        env[f'GIT_{role}_DATE'] = '2000-01-01T00:00:00Z'

    def run(*args, fails=False):
        start = time.perf_counter_ns()
        p = subprocess.run(args, cwd=work, env=env, capture_output=True, check=not fails)
        elapsed = (time.perf_counter_ns() - start) / 1e6
        if fails:
            assert p.returncode and b'merge conflict' in p.stderr, p
        return p.stdout.strip(), elapsed

    git = ['git', '--git-dir=.cogit', '--work-tree=.']
    path = work / 'text'
    lines = [f'{i:06}\n' for i in range(count)]
    a, b = 1, count - 2
    run(binary, 'init')
    path.write_text(''.join(lines))
    run(binary, 'track', 'text')
    run(binary, 'save', 'root')
    run(binary, 'switch', 'topic')
    other = lines.copy()
    other[a if conflict else b] = 'topic\n'
    path.write_text(''.join(other))
    run(binary, 'save', 'topic')
    run(binary, 'switch', 'main')
    lines[a] = 'main\n'
    path.write_text(''.join(lines))
    run(binary, 'save', 'main')
    assert run(binary, 'merge-base', 'main', 'topic')[0] == run(*git, 'merge-base', 'main', 'topic')[0]
    _, refusal = run(binary, 'merge', 'topic', fails=True)
    record = dict(lines=count, conflict=conflict, path_refusal_ms=refusal)
    if not conflict:
        tree, record['git_tree_ms'] = run(*git, 'merge-tree', '--write-tree', 'main', 'topic')
    _, record['line_ms'] = run(binary, 'merge', '--lines', 'topic', fails=conflict)
    if conflict:
        assert run(*git, 'ls-files', '-u')[0].count(b'\ttext') == 3
        _, record['abort_ms'] = run(binary, 'merge', '--abort')
    else:
        assert run(*git, 'rev-parse', 'HEAD^{tree}')[0] == tree
        lines[b] = 'topic\n'
    assert path.read_text() == ''.join(lines)
    return record


if __name__ == '__main__':
    binary = Path(sys.argv[1]).resolve(strict=True)
    for size in (100, 10000):
        for conflict in (False, True):
            rows = []
            for _ in range(5):
                with tempfile.TemporaryDirectory(prefix='cogit-merge-') as d:
                    rows.append(trial(binary, Path(d), size, conflict))
                assert not Path(d).exists()
            med = {k: median(r[k] for r in rows) for k in rows[0] if k.endswith('_ms')}
            print(json.dumps(dict(lines=size, conflict=conflict, median=med, runs=rows)), flush=True)
