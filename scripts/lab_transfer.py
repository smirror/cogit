"""Cut a real local Git service stream in disposable fixtures, never over a network."""
import os
from pathlib import Path
import resource
import shutil
import signal
import subprocess
import sys
import tempfile


def proxy(args):
    # This copy runs only inside the fixture's bin/. Keep the real service's
    # stdin; relay stdout packet by packet so the fault occurs after discovery.
    root = Path(__file__).resolve().parent.parent
    git = (root / 'git-path').read_text()
    fault = (root / 'fault').read_text()
    service = 'receive-pack' if fault == 'lost' else 'upload-pack'
    if args[0] != service:
        os.execv(git, [git, *args])
    assert Path(args[-1]) == root / 'peer'
    with subprocess.Popen([git, *args], stdout=subprocess.PIPE) as server:
        section = 0
        for header in iter(lambda: server.stdout.read(4), b''):
            size = int(header, 16)
            data = server.stdout.read(max(0, size - 4))
            if section == 2 and data.startswith(b'\x01PACK'):
                if fault == 'damage':
                    data = data[:-1] + bytes([data[-1] ^ 1])
                elif fault == 'race':
                    # Simulate a native writer that ignores CoGit's workspace guard.
                    subprocess.run([git, '--git-dir', root / 'reader/.cogit', 'update-ref',
                                    'refs/remotes/origin/main', 'HEAD'], check=True)
                (root / 'injected').write_text(fault)
            if fault == 'lost' and section == 1:
                if data.startswith(b'ok refs/heads/main'):
                    (root / 'injected').write_text(fault)
            else:
                sys.stdout.buffer.write(header + data)
                sys.stdout.buffer.flush()
            if size == 0:
                section += 1
        return server.wait()


def exercise(root, binary):
    path = os.environ['PATH']
    env = dict(PATH=path, TMPDIR=str(root), HOME=str(root), GIT_CONFIG_NOSYSTEM='1', LC_ALL='C')
    for role in ('AUTHOR', 'COMMITTER'):
        env[f'GIT_{role}_NAME'] = 'Local Lab'
        env[f'GIT_{role}_EMAIL'] = 'local@example.org'
    peer, reader, writer = (root / name for name in ('peer', 'reader', 'writer'))
    wrapper = root / 'bin/git'
    wrapper.parent.mkdir()
    (root / 'git-path').write_text(str(Path(shutil.which('git')).absolute()))
    wrapper.write_text(f'#!{sys.executable}\n' + Path(__file__).read_text())
    wrapper.chmod(0o700)

    def run(cwd, *args, fault=None, expected=None):
        settings = env.copy()
        if fault:
            (root / 'fault').write_text(fault)
            settings['PATH'] = f'{wrapper.parent}:{path}'
        cmd = args if args[0] == 'git' else (binary, *args)
        output = subprocess.run(cmd, cwd=cwd, env=settings, capture_output=True, timeout=30)
        if fault:
            assert (root / 'injected').read_text() == fault
            assert output.returncode == 1 and expected in output.stderr, output
        else:
            output.check_returncode()
        return output.stdout.strip()

    run(root, 'git', 'init', '--bare', '-b', 'main', peer)
    writer.mkdir()
    run(writer, 'init')
    (writer / 'note').write_text('old')
    run(writer, 'track', 'note')
    old = run(writer, 'save', 'old')
    run(writer, 'push', peer, 'main')
    run(root, 'clone', peer, reader)
    (writer / 'note').write_text('new')
    new = run(writer, 'save', 'new')
    run(writer, 'push', peer, 'main', fault='lost', expected=b'outcome unknown')
    assert run(peer, 'git', 'rev-parse', 'HEAD') == new
    assert new in run(writer, 'ls-remote', peer)
    print('Lost report: peer advanced, client reported unknown; rechecked without retry')
    (reader / 'other').write_text('private')
    run(reader, 'track', 'other')
    local = run(reader, 'save', 'private')
    index = reader / '.cogit/index'
    initial = index.read_bytes()
    for fault, reason, tracking in [('damage', b'checksum', old), ('race', b'changed', local)]:
        run(reader, 'fetch', peer, 'main', fault=fault, expected=reason)
        assert run(reader, 'rev-parse', 'refs/remotes/origin/main') == tracking
        assert run(reader, 'rev-parse', 'HEAD') == local and index.read_bytes() == initial
        assert (reader / 'note').read_text() == 'old' and (reader / 'other').read_text() == 'private'
        run(reader, 'check', '--full')
        run(reader, 'git', '--git-dir=.cogit', 'fsck', '--strict')
        print(f'Fetch {fault}: preserved expected ref, HEAD, index and working files')
    # Force a real short write during checkout, not a machine-wide disk fill.
    # This tests EFBIG, not every failure mode of a full filesystem.
    (writer / 'note').write_bytes(b'z' * 8192)
    large = run(writer, 'save', 'larger')
    run(writer, 'push', peer, 'main')

    def limit_file():
        signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
        resource.setrlimit(resource.RLIMIT_FSIZE, (1024, 1024))

    limited = subprocess.run([binary, 'clone', peer, 'limited'], cwd=root, env=env,
                             preexec_fn=limit_file, capture_output=True, timeout=30)
    assert limited.returncode == 1 and b'file too large' in limited.stderr.lower(), limited
    assert not (root / 'limited').exists() and not list(root.glob('.cogit-clone-*'))
    assert run(peer, 'git', 'rev-parse', 'HEAD') == large
    run(root, 'clone', peer, 'limited')
    assert (root / 'limited/note').read_bytes() == (writer / 'note').read_bytes()
    run(peer, 'git', 'fsck', '--strict')
    print('File-size limit: refused checkout cleaned up; retry matched all 8192 bytes')


if __name__ == '__main__':
    if Path(__file__).name == 'git':
        sys.exit(proxy(sys.argv[1:]))
    if not __debug__:
        sys.exit('Run without -O; this lab checks its assertions.')
    with tempfile.TemporaryDirectory(prefix='cogit-transfer-') as tmp:
        exercise(Path(tmp).resolve(), Path(sys.argv[1]).resolve(strict=True))
    assert not Path(tmp).exists()
    print('Transfer fault fixtures removed')
