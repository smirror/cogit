"""Measure sparse materialization and clean replay; check actual working bytes."""
import json
from pathlib import Path
import statistics
import sys
import tempfile
from save_cost.run import Fixture, measure, tree_state


def sparse(f, exe):
    f.seed(200, 'normal')
    for step, expected in [(['set', 'd00000'], 100), (['disable'], 200)]:
        row, _ = measure(f, exe, ['sparse-checkout', *step])
        assert row['code'] == 0 and not f.cmd(exe, 'status'), row
        paths = list(f.work.glob('d*/f*'))
        hidden = sum(x.startswith(b'S ') for x in f.git('ls-files', '-t').splitlines())
        assert len(paths) == expected == 200 - hidden
        for i, path in enumerate(f.paths):
            if i < expected:
                assert (f.work / path).read_bytes() == f'value {i:06}\n'.encode()
                assert not (f.work / path).stat().st_mode & 0o111
            else:
                assert not (f.work / path).exists()
        print(json.dumps(dict(step=step, files=len(paths), bytes=sum(p.stat().st_size for p in paths),
                              skipped=hidden, **row)))
    print('Metadata differences before refresh:', len(f.git('diff-files', '--name-only').splitlines()))
    f.cmd(exe, 'update-index', '--refresh')
    assert not f.git('diff-files', '--name-only')
    assert f.untouched == tree_state(f.work / '.git')


def replay(f, exe, command, count):
    def content(i):
        return f'{i:063}\n'.encode()

    for n in range(32):
        (f.work / f'f{n:02}').write_bytes(content(n))
    f.cmd(exe, 'track', '.')
    f.cmd(exe, 'save', 'base')
    f.cmd(exe, 'switch', 'topic')
    for i in range(1, count + 1):
        (f.work / 'f00').write_bytes(content(i))
        f.cmd(exe, 'save', f'topic {i}')
    f.cmd(exe, 'switch', 'main')
    (f.work / 'f01').write_bytes(content(99))
    main = f.cmd(exe, 'save', 'upstream')
    target = 'topic'
    if command == 'rebase':
        f.cmd(exe, 'switch', 'topic')
        target = 'main'
    row, out = measure(f, exe, [command, target])
    assert row['code'] == 0 and out == f.git('rev-parse', 'HEAD'), row
    assert f.git('rev-parse', f'HEAD~{count}') == main
    assert (f.work / 'f00').read_bytes() == content(count)
    assert (f.work / 'f01').read_bytes() == content(99)
    assert f.untouched == tree_state(f.work / '.git')
    return row


if __name__ == '__main__':
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='sparse-lab-') as tmp:
        sparse(Fixture(Path(tmp), binary), binary)
    assert not Path(tmp).exists()
    for op, patches in [('cherry-pick', 1), ('rebase', 1), ('rebase', 10)]:
        trials = []
        for _ in range(6):
            with tempfile.TemporaryDirectory(prefix='replay-lab-') as tmp:
                trials.append(replay(Fixture(Path(tmp), binary), binary, op, patches))
            assert not Path(tmp).exists()
        print(json.dumps(dict(command=op, patches=patches,
                              median_ms=statistics.median(x['wall_ns'] for x in trials[1:]) / 1e6,
                              median_rss=statistics.median(x['rss_bytes'] for x in trials[1:]),
                              samples=trials)))
