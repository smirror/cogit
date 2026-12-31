"""Keep a real Git ref transaction open across a competing release CLI save."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile


def exercise(cli, root):
    work = root / 'checkout'
    work.mkdir()
    env = dict(PATH=os.environ['PATH'], HOME=str(root), GIT_CONFIG_NOSYSTEM='1',
               GIT_ATTR_NOSYSTEM='1', LC_ALL='C', TMPDIR=str(root))
    for role in ('AUTHOR', 'COMMITTER'):
        env[f'GIT_{role}_NAME'] = 'Local test'
        env[f'GIT_{role}_EMAIL'] = 'test@example.org'
    git = ['git', '--git-dir=.cogit', '--work-tree=.']

    def run(*args):
        return subprocess.run(args, cwd=work, env=env, check=True, timeout=30,
                              stdout=subprocess.PIPE).stdout.strip()

    run(cli, 'init')
    note = work / 'note'
    note.write_bytes(b'base')
    run(cli, 'track', 'note')
    head = run(cli, 'save', 'base')
    tree = run(*git, 'rev-parse', 'HEAD^{tree}')
    other = run(*git, 'commit-tree', tree, '-p', head, '-m', 'native writer')
    note.write_bytes(b'local')
    meta = work / '.cogit'
    index = (meta / 'index').read_bytes()
    lock = meta / 'refs/heads/main.lock'
    with subprocess.Popen([*git, 'update-ref', '--stdin'], cwd=work, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as writer:
        try:
            writer.stdin.write(b'start\nupdate refs/heads/main ' + other + b' ' + head + b'\nprepare\n')
            writer.stdin.flush()
            assert writer.stdout.readline() == b'start: ok\n'
            assert writer.stdout.readline() == b'prepare: ok\n'
            held = lock.read_bytes()
            result = subprocess.run([cli, 'save', 'competing', 'note'], cwd=work, env=env,
                                    capture_output=True, timeout=30)
            assert result.returncode == 1 and b'lock' in result.stderr and not result.stdout, result
            assert run(*git, 'rev-parse', 'HEAD') == head and lock.read_bytes() == held
            assert (meta / 'index').read_bytes() == index and note.read_bytes() == b'local'
            assert not (meta / 'worktree-recovery').exists()
            writer.stdin.write(b'commit\n')
            writer.stdin.close()
            assert writer.stdout.readline() == b'commit: ok\n' and writer.wait(timeout=30) == 0
        finally:
            if writer.poll() is None:
                writer.stdin.close()
                writer.wait(timeout=30)
    assert run(*git, 'rev-parse', 'HEAD') == other and not lock.exists()
    saved = run(cli, 'save', 'retry', 'note')
    assert run(*git, 'rev-parse', 'HEAD') == saved and run(*git, 'rev-parse', 'HEAD^') == other
    assert run(*git, 'show', 'HEAD:note') == note.read_bytes() == b'local'
    run(cli, 'check', '--full')
    run(*git, 'fsck', '--strict')
    print('PASS native prepare, competing save refusal, Git commit, explicit retry and both checks')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error('assertions must be enabled')
    with tempfile.TemporaryDirectory(prefix='cogit-save-writer-') as tmp:
        exercise(args.binary.resolve(strict=True), Path(tmp))
    assert not Path(tmp).exists()
    print('Removed save fixture')
