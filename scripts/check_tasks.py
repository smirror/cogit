"""Run five disposable CLI tasks: python3 scripts/check_tasks.py PATH_TO_COGIT."""
import argparse
from pathlib import Path
import subprocess
import tempfile


def task(binary, home, number):
    work = home / 'work'
    work.mkdir()
    env = dict(PATH='/usr/bin:/bin', HOME=str(home), TMPDIR=str(home),
               XDG_CONFIG_HOME=str(home), XDG_CACHE_HOME=str(home), LC_ALL='C', TZ='UTC',
               GIT_CONFIG_NOSYSTEM='1', GIT_ATTR_NOSYSTEM='1',
               GIT_AUTHOR_DATE='@1700000000 +0000', GIT_COMMITTER_DATE='@1700000000 +0000')

    def run(*args, refuse=False):
        result = subprocess.run(args, cwd=work, env=env, text=True, timeout=15,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT)
        ok = (result.returncode > 0 if refuse else result.returncode == 0)
        if args[0] == binary or not ok:
            print('$ cogit' if args[0] == binary else '$ git', *args[1:],
                  f'[expected {"refusal" if refuse else 0}, exit {result.returncode}]')
            if result.stdout:
                print(result.stdout.rstrip().replace(str(home), '<home>'))
        if not ok:
            raise AssertionError('unexpected exit')
        return result.stdout

    def git(*args):
        return run('git', '--git-dir=.cogit', '--work-tree=.', *args)

    def view():
        run(binary)
        run(binary, 'context')

    def check(tree, files, branch='main', tip=None, staged=None):
        head = {p: git('show', 'HEAD:' + p) for p in git('ls-tree', '--name-only', '-r', 'HEAD').splitlines()}
        index = {p: git('show', ':' + p) for p in git('ls-files').splitlines()}
        disk = {p.name: p.read_text() for p in sorted(work.iterdir()) if p.name != '.cogit'}
        oid = git('rev-parse', 'HEAD').strip()
        expected = (branch, tree, tree if staged is None else staged, files, True)
        actual = (git('symbolic-ref', '--short', 'HEAD').strip(), head, index, disk, tip is None or tip == oid)
        print('branch, HEAD, index, files, tip matches:')
        print(' expected', expected)
        print(' actual  ', actual)
        if expected != actual:
            raise AssertionError('state mismatch')
        return oid

    def write(name, value):
        print(f'write {name} = {value!r}')
        (work / name).write_text(value)

    print(f'\nTask {number}')
    if number == 1:
        run(binary, '--version')
        print(run('git', '--version').strip())
    run(binary, 'init')
    if number == 1:
        view()
    run(binary, 'config', 'user.name', 'Demo')
    run(binary, 'config', 'user.email', 'demo@example.invalid')
    if number == 3:
        write('note', 'A')
        run(binary, 'pick', 'note')
        write('note', 'B')
        view()
        print('Prediction: save A; leave B on disk.')
        run(binary, 'save', 'picked')
        check({'note': 'A'}, {'note': 'B'})
        return

    base = {'note': 'A'}
    if number == 2:
        base['other'] = 'X'
    for name, value in base.items():
        write(name, value)
    if number == 1:
        view()
    run(binary, 'track', '.')
    if number == 1:
        view()
    run(binary, 'save', 'first')
    original = check(base, base)
    if number == 2:
        write('note', 'B')
        write('other', 'Y')
        view()
        run(binary, 'save', 'one', 'note')
        check({'note': 'B', 'other': 'X'}, {'note': 'B', 'other': 'Y'})
    elif number == 4:
        run(binary, 'switch', 'topic')
        write('extra', 'saved')
        run(binary, 'track', 'extra')
        run(binary, 'save', 'extra')
        topic = git('rev-parse', 'HEAD').strip()
        run(binary, 'switch', 'main')
        write('extra', 'local')
        view()
        run(binary, 'switch', 'topic', refuse=True)
        check(base, dict(base, extra='local'), tip=original)
        view()
        print('move extra to backup')
        (work / 'extra').rename(work / 'backup')
        run(binary, 'switch', 'topic')
        check(dict(base, extra='saved'), dict(base, extra='saved', backup='local'), 'topic', topic)
    elif number == 5:
        run(binary, 'mv', 'note', 'draft')
        # mv registers the new path with an empty index blob until save.
        moved = {'draft': 'A'}
        view()
        run(binary, 'undo', '--preview')
        check(base, moved, tip=original, staged={'draft': ''})
        run(binary, 'undo')
        check(base, base, tip=original)
        view()
        run(binary, 'redo')
        check(base, moved, tip=original, staged={'draft': ''})


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    failures = 0
    for number in range(1, 6):
        with tempfile.TemporaryDirectory(prefix='cogit-task-') as tmp:
            try:
                task(binary, Path(tmp).resolve(), number)
            except (AssertionError, OSError, subprocess.TimeoutExpired) as error:
                failures += 1
                print('FAIL:', str(error).replace(tmp, '<home>').replace(str(binary), 'cogit'))
        if Path(tmp).exists():
            raise RuntimeError('temporary directory not removed')
    print(f'\n{5 - failures}/5 passed; temporary directories removed')
    raise SystemExit(bool(failures))
