"""Execute the English implementation labs in a trusted source checkout.

As with Cargo tests, review the code (including the shell examples) first.
All repositories and HOME directories used by the examples are disposable.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / 'target/release/cogit'
CHAPTERS = ['course', 'index', 'split', 'sparse', 'diff', 'blame', 'merge', 'refs', 'expiry', 'reftable', 'pack', 'midx', 'gc', 'graph', 'replay', 'interactive', 'hash', 'convert', 'transfer']


def environment(tmp):
    home = tmp / 'home'
    home.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith(('GIT_', 'COGIT_', 'XDG_'))}
    env.setdefault('RUSTUP_HOME', str(Path.home() / '.rustup'))
    env.setdefault('CARGO_HOME', str(Path.home() / '.cargo'))
    env.update(PATH=f'{BIN.parent}{os.pathsep}{env["PATH"]}', HOME=str(home), TMPDIR=str(tmp),
               GIT_CONFIG_NOSYSTEM='1', GIT_ATTR_NOSYSTEM='1', LC_ALL='C',
               CARGO_BUILD_JOBS='2', RUST_TEST_THREADS='2')
    for role in ('AUTHOR', 'COMMITTER'):
        env[f'GIT_{role}_NAME'] = 'Lab'
        env[f'GIT_{role}_EMAIL'] = 'lab@example.org'
        env[f'GIT_{role}_DATE'] = '2000-01-01T00:00:00Z'
    return env


def chapter(name, tmp):
    env = environment(tmp)
    work = tmp / 'work'
    work.mkdir()
    guide = 'course.md' if name == 'course' else f'internals-{name}.md'
    doc = (ROOT / 'docs' / guide).read_text()
    blocks = re.findall(r'^```sh\n(.*?)^```$', doc, re.M | re.S)
    assert blocks, name
    if name in ('index', 'sparse', 'merge', 'pack'):
        subprocess.run([BIN, 'init'], cwd=work, env=env, check=True)
    for i, script in enumerate(blocks):
        inside = name in ('course', 'index', 'sparse', 'blame', 'merge', 'interactive', 'expiry', 'reftable', 'hash', 'convert', 'transfer') or (
            name in ('pack', 'midx') and i == 0)
        cwd = work if inside else ROOT
        if name == 'merge' and script.startswith('cogit init\n'):
            cwd = tmp / f'merge-{i}'
            cwd.mkdir()
        elif name == 'merge' and script.startswith('cargo test '):
            cwd = ROOT
        print(f'=== {name} example {i + 1} ===', flush=True)
        subprocess.run(['bash', '-euo', 'pipefail', '-c', script], cwd=cwd,
                       env=env, check=True)
    if name in ('index', 'sparse', 'transfer'):
        lab = {'index': 'lab_index.py', 'sparse': 'lab_sparse_index.py', 'transfer': 'lab_transfer.py'}[name]
        subprocess.run(['python3', '-B', ROOT / 'scripts' / lab, BIN], cwd=ROOT, env=env, check=True)


def upgrade(old, tmp):
    env = environment(tmp)
    work = tmp / 'work'
    work.mkdir()

    def run(*cmd):
        return subprocess.run(cmd, cwd=work, env=env, stdout=subprocess.PIPE, check=True).stdout

    run(old, 'init')
    path = work / 'a'
    path.write_bytes(b'old\n')
    run(old, 'track', 'a')
    tip = run(old, 'save', 'base')
    path.write_bytes(b'private\n')
    run(old, 'shelve')
    # Open a restored copy, not the only copy of the older repository.
    original = work
    work = shutil.copytree(original, tmp / 'restored')
    path = work / 'a'
    assert run(BIN, 'rev-parse', 'HEAD') == tip
    run(BIN, 'update-index', '--refresh')
    run(BIN, 'update-index', '--split-index')
    run(BIN, 'pack-refs', '--all')
    run(BIN, 'gc', '--apply')
    run(BIN, 'unshelve')
    assert path.read_bytes() == b'private\n'
    run(BIN, 'undo')
    assert path.read_bytes() == b'old\n'
    run(BIN, 'redo')
    assert path.read_bytes() == b'private\n'
    run(BIN, 'check', '--full')
    run('git', '--git-dir=.cogit', '--work-tree=.', 'fsck', '--strict')
    work = original
    assert run(old, 'rev-parse', 'HEAD') == tip
    run(old, 'unshelve')
    assert (original / 'a').read_bytes() == b'private\n'
    print('Old shelf, split index, packed refs, collection, undo/redo and Git fsck: OK', flush=True)
    print('Restored copy upgraded; original still opens with', run(old, '--version').decode(), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', type=Path, help='also upgrade a fixture written by this older CLI')
    parser.add_argument('--only', choices=CHAPTERS + ['upgrade'], action='append')
    args = parser.parse_args()
    if args.only and 'upgrade' in args.only and not args.baseline:
        parser.error('upgrade needs --baseline')
    subprocess.run(['cargo', 'build', '--release', '--locked', '-j', '2'], cwd=ROOT, check=True)
    for name in args.only or CHAPTERS + (['upgrade'] if args.baseline else []):
        with tempfile.TemporaryDirectory(prefix=f'cogit-{name}-') as d:
            if name == 'upgrade':
                upgrade(args.baseline.resolve(strict=True), Path(d))
            else:
                chapter(name, Path(d))
        assert not Path(d).exists()
        print(f'PASS {name}; fixture removed', flush=True)


if __name__ == '__main__':
    main()
