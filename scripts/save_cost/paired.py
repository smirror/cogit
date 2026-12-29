"""Compare two shipping save commands on identical warm, disposable inputs."""
import argparse
import json
from pathlib import Path
from statistics import median
import tempfile

from run import Fixture, digest, measure


def trials(home, size, binaries, pairs, shape):
    f = Fixture(home, binaries['before'])
    f.seed(size, shape)
    f.modify(1, shape)
    logs = [f.meta / 'logs' / name for name in ['HEAD', 'refs/heads/main']]
    initial = {path: path.read_bytes() if path.exists() else None for path in logs}
    hashes = {label: digest(exe) for label, exe in binaries.items()}
    for pair in range(-2, pairs):
        order = list(binaries)
        if pair % 2:
            order.reverse()
        for label in order:
            row, out = measure(f, binaries[label], ['save', 'measure', *f.selected])
            assert row['code'] == 0 and out == f.expected, row
            for path, body in initial.items():
                written = path.read_bytes()
                assert written.startswith(body or b'')
                added = written[len(body or b''):].splitlines()
                assert len(added) == 1 and added[0].split()[:2] == [f.base, out]
                if body is None:
                    path.unlink()  # Only the log generated in this trial.
                else:
                    path.write_bytes(body)
            f.check_reset(True)
            if pair >= 0:
                yield dict(n=size, shape=shape, binary=hashes[label], case=label,
                           pair=pair, order=order.index(label), commit=out.decode(),
                           tree=f.tree.decode(), work=f.native['sha256'], **row)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('before', type=Path)
    parser.add_argument('after', type=Path, nargs='?')
    parser.add_argument('--pairs', type=int, default=16)
    parser.add_argument('--shape', choices=['normal', 'shared', 'wide', 'deep'], default='normal')
    args = parser.parse_args()
    if args.pairs < 2 or args.pairs % 2:
        parser.error('use an even number of trials (at least two)')
    binaries = {'before': args.before.resolve(strict=True)}
    if args.after:
        binaries['after'] = args.after.resolve(strict=True)
    for size in [100, 1000]:
        with tempfile.TemporaryDirectory(prefix='cogit-paired-') as tmp:
            samples = list(trials(Path(tmp), size, binaries, args.pairs, args.shape))
        assert not Path(tmp).exists()
        for row in samples:
            print(json.dumps(row), flush=True)
        for label in binaries:
            rows = [r for r in samples if r['case'] == label]
            stats = {key: median(r[key] for r in rows)
                     for key in ['wall_ns', 'cpu_ns', 'rss_bytes', 'in_blocks', 'out_blocks']}
            stats['mad_ns'] = median(abs(r['wall_ns'] - stats['wall_ns']) for r in rows)
            print(json.dumps(dict(summary=label, n=size, shape=args.shape, **stats)), flush=True)


if __name__ == '__main__':
    main()
