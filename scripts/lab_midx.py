"""Compare last-pack lookups with and without a Git multi-pack index."""
import json
from pathlib import Path
import shutil
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter_ns

from save_cost.run import environment


def run(root, binary):
    env = environment(root)
    plain, indexed = root / 'plain', root / 'indexed'
    plain.mkdir()

    def cmd(work, *args, data=None):
        return subprocess.run(args, input=data, cwd=work, env=env,
                              stdout=subprocess.PIPE, check=True).stdout

    git = ['git', '--git-dir=.cogit', '--work-tree=.']
    cmd(plain, binary, 'init')
    objects = plain / '.cogit/objects'
    (objects / 'pack').mkdir(exist_ok=True)
    packs = {}
    for i in range(64):
        body = f'packed object {i}\n'.encode()
        oid = cmd(plain, *git, 'hash-object', '-w', '--stdin', data=body).strip().decode()
        name = cmd(plain, *git, 'pack-objects', '--threads=1', '.cogit/objects/pack/pack',
                   data=f'{oid}\n'.encode()).strip()
        packs[name] = oid, body
    # Only remove loose copies in this generated fixture, after verifying packs.
    cmd(plain, binary, 'verify-pack')
    for oid, _ in packs.values():
        (objects / oid[:2] / oid[2:]).unlink()
    assert len(packs) == 64
    shutil.copytree(plain, indexed)
    command = ['multi-pack-index', 'verify']
    cmd(indexed, binary, 'multi-pack-index', 'write')
    cmd(indexed, *git, *command)
    cmd(indexed, binary, *command)
    oid, body = packs[max(packs)]
    args = ['cat-file', '-p', oid]
    assert cmd(indexed, *git, *args) == body == cmd(plain, *git, *args)
    results = {plain: [], indexed: []}
    for i in range(14):
        for work in ((plain, indexed) if i % 2 == 0 else (indexed, plain)):
            start = perf_counter_ns()
            result = cmd(work, binary, *args)
            elapsed = perf_counter_ns() - start
            assert result == body
            if i >= 2:
                results[work].append(elapsed)
    print(json.dumps(dict(packs=len(packs), oid=oid,
                          bytes=(indexed / '.cogit/objects/pack/multi-pack-index').stat().st_size,
                          samples_ns={w.name: v for w, v in results.items()},
                          median_ns={w.name: median(v) for w, v in results.items()})))


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(prefix='cogit-midx-') as tmp:
        run(Path(tmp), Path(sys.argv[1]).resolve(strict=True))
    assert not Path(tmp).exists()
