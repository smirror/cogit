"""Execute trusted guide examples with a prebuilt cogit, Bash, Zsh and Git.

Review the shell commands before running, as for check_internals.py.
"""
import os
from pathlib import Path
import re
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]

# Postconditions run in the same shell as each block, preserving variables.
COURSE = {
    'repository': ['''
        line 'ref: refs/heads/main'
        line refs/heads/main
        test ! -e .cogit/refs/heads/main
        expect_empty cogit status
    '''],
    'objects': ['''
        test "$(cat "$out")" = "$(printf 'blob\\n2\\nA')"
    ''', '''
        g ls-tree "$tree" > "$HOME/tree"
        cmp "$out" "$HOME/tree"
    '''],
    'staging': ['''
        entry=$(g ls-files --stage)
        test "$(cat "$out")" = "$(printf '%s\\n%s' "$entry" "$entry")"
        test "$(g show :note)" = A
        test "$(cat note)" = B
    '''],
    'status-diff': ['''
        contains 'Picked for save'
        contains 'Not picked'
        line 'AM note'
        line +A
        line -A
        line +B
        test "$(g --no-optional-locks status --short -- note)" = 'AM note'
        # Compare the changed lines, not tool-specific patch headers.
        for opt in --cached ''; do
            echo "git diff${opt:+ $opt} (same note, before the first save)"
            g diff $opt > "$HOME/git.patch"
            cogit diff $opt > "$HOME/cogit.patch"
            grep -E '^[+-][AB]$' "$HOME/git.patch" > "$HOME/git.lines"
            grep -E '^[+-][AB]$' "$HOME/cogit.patch" > "$HOME/cogit.lines"
            cmp "$HOME/git.lines" "$HOME/cogit.lines"
            cat "$HOME/git.lines"
            if test -n "$opt"; then
                test "$(cat "$HOME/git.lines")" = '+A'
            else
                test "$(cat "$HOME/git.lines")" = "$(printf '%s\\n' -A +B)"
            fi
        done
        cogit diff --staged > "$HOME/staged"
        cogit diff --cached > "$HOME/cached"
        cmp "$HOME/staged" "$HOME/cached"
    '''],
    'commits': ['''
        line ' M note'
        contains "$blob"
        saved=$(g rev-parse HEAD:note)
        line "$saved"
        test "$(grep -Fxc "$(printf 'M\\tnote')" "$out")" = 2
        echo 'PASS after record A: cogit diff main --name-status and Git both report M note'
        test "$(g show HEAD:note)" = B
        expect_empty cogit diff main --name-status
        expect_empty cogit status
    '''],
    'history': ['''
        { read -r newest; read -r previous; } < "$out"
        [[ $newest == *'record B' && $previous == *'record A' ]]
        line "parent $first"
        line -A
        line +B
        cogit show "$first" > "$out"
        line +A
        expect_empty cogit diff
        test "$(cogit rev-parse 'HEAD@{0}')" = "$second"
        test "$(cogit show 'main@{1}')" = "$(cat "$out")"
    '''],
    'branches': ['''
        line '* topic'
        line '* main'
        cogit log topic > "$out"
        contains 'add extra'
        test "$(g rev-parse topic)" = "$topic_tip"
        test "$(g rev-parse HEAD)" = "$second"
    '''],
    'merge': ['''
        line "Fast-forward $topic_tip"
        line 'on topic'
        line 'Already up to date'
    ''', '''
        line "parent $left"
        line "parent $right"
        test "$(g log -1 --format=%P)" = "$left $right"
        expect_empty cogit status
    '''],
    'restore': ['''
        line 'MD note'
        line 'M  note'
        test "$(g show :note)" = D
        printf 'edit\\n' > note
        refused 'modified file' cogit restore note
        test "$(cat note)" = edit
        cogit restore --expect "$(cogit hash note)" note
        test "$(cat note)" = D
    '''],
    'check': ['''
        test "$(grep -c '^OK' "$out")" = 2
        test "$(cogit status)" = 'M  note'
    '''],
}

EXERCISES = {
    'config': ['''
        line 'user.name=cogit Demo'
        line user.email=demo@example.com
        cd "$HOME"
    ''', '''
        line 'user.name=cogit Demo'
        line user.email=demo@example.com
        test "$(cogit config --global --list)" = 'user.name=cogit Demo'
        cd "$repo"
        test "$(cogit config user.email)" = demo@example.com
        cogit config --global --unset user.name
    '''],
    'tracking': ['''
        line +ready
        test "$(g show HEAD:note)" = ready
    ''', '''
        test "$(g ls-tree --name-only HEAD^)" = note
        test "$(g show HEAD^:note)" = "$(cat note)"
        test "$(g show HEAD:extra)" = 'another file'
    ''', '''
        test "$(g ls-tree --name-only HEAD)" = note
        test "$(cat extra)" = 'another file'
        refused 'not tracked' cogit save 'Not tracked' extra
    '''],
    'editing-saves': ['''
        line +ready
        line +draft
        test "$(g show HEAD:note)" = ready
        test "$(g show "$original:note")" = draft
        amended=$(g rev-parse HEAD)
        refused 'nothing to amend' cogit amend
    ''', '''
        line '+later edit'
        test "$(g rev-list --count HEAD)" = 1
        test "$(g show HEAD:note)" = "$(printf 'ready\\nlater edit')"
        test "$(g rev-parse refs/cogit/backup/"$amended")" = "$amended"
    ''', '''
        test "$(g rev-parse rescue)" = "$original"
        test "$(g symbolic-ref HEAD)" = refs/heads/main
        line +draft
    '''],
    'operations': ['''
        contains shelve
        test "$(g symbolic-ref HEAD)" = refs/heads/review
        main_tip=$(g rev-parse main)
        test "$(g rev-parse HEAD)" = "$main_tip"
        test "$(cat note)" = "$(printf 'base\\ndraft\\nsecond draft')"
    ''', '''
        test "$(grep -c '^undo save' "$out")" = 2
        test "$(grep -c '^redo save' "$out")" = 2
        contains "refs/heads/main -> $parent"
        contains "refs/heads/main -> $tip"
        test "$(g rev-parse main)" = "$tip"
        test "$(cat note)" = "$(printf 'base\\nedit')"
    ''', '''
        test "$(g symbolic-ref HEAD)" = refs/heads/main
        test "$(cat note)" = "$(printf 'base\\nedit')"
        test "$(g show HEAD:note)" = base
    '''],
}

HELPERS = r'''
out="$HOME/output"
g() { git --git-dir=.cogit --work-tree=. "$@"; }
line() { grep -Fxq -- "$1" "$out"; }
contains() { grep -Fq -- "$1" "$out"; }
# A failed command substitution can look like successful empty output.
expect_empty() {
    "$@" > "$HOME/empty"
    test ! -s "$HOME/empty"
}
refused() {
    reason=$1; shift
    if "$@" 2> "$HOME/error"; then echo "unexpected success: $*"; exit 1; fi
    grep -Fq "$reason" "$HOME/error"
    cat "$HOME/error"
}
'''
INIT = '''
cogit init
cogit config user.name 'cogit Demo'
cogit config user.email demo@example.com
'''
BASE = r'''
printf 'base\n' > note
cogit track note
cogit save Base
'''


def examples():
    blocks = {}
    for name in ['README', *COURSE, *EXERCISES, 'recovery', 'cli']:
        doc = (ROOT / 'docs' / f'{name}.md').read_text(encoding='utf8')
        blocks[name] = re.findall(r'^```(sh|bash|zsh)\n(.*?)^```$', doc, re.M | re.S)
        expected = {'README': ['sh'], 'cli': ['bash', 'zsh'], 'recovery': []}.get(name)
        if expected is None:
            expected = ['sh'] * len(COURSE.get(name) or EXERCISES[name])
        if [shell for shell, _ in blocks[name]] != expected:
            raise SystemExit(f'{name}.md: review changed examples and prerequisites')
    return blocks


def steps(blocks, name, checks):
    for i, ((_, block), check) in enumerate(zip(blocks[name], checks, strict=True), 1):
        label = f'{name}.md sh {i}'
        yield f'echo "Running {label}"\n{{\n{block}}} > "$out"\ncat "$out"\n{check}\necho "PASS {label}"'


def run(home, name, *commands, shell='bash'):
    repo = home / name
    repo.mkdir()
    env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home), TMPDIR=str(home),
               PATH=f'{home}/target/debug:{os.environ["PATH"]}', LC_ALL='C',
               GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull,
               GIT_ATTR_NOSYSTEM='1', GIT_CEILING_DIRECTORIES=str(home),
               GIT_AUTHOR_DATE='@1700000000 +0000', GIT_COMMITTER_DATE='@1700000000 +0000')
    args = ['zsh', '-fe'] if shell == 'zsh' else ['bash', '-eu', '-o', 'pipefail']
    script = '\n'.join([HELPERS, 'repo=$PWD', *commands])
    result = subprocess.run([*args, '-c', script], cwd=repo, env=env, stdin=subprocess.DEVNULL)
    if result.returncode:
        raise SystemExit(f'{name}: guide failed ({result.returncode})')


COMPLETION = {
    'bash': '''
        complete -p cogit | grep _cogit
        COMP_WORDS=(cogit uns); COMP_CWORD=1
        _cogit cogit uns cogit
        test "${COMPREPLY[*]}" = 'unsave unshelve'
    ''',
    'zsh': '''
        test "${_comps[cogit]}" = _cogit
        # Inspect the choices passed to Zsh's interactive menu renderer.
        _describe() { print -l -- "${commands[@]%%:*}"; }
        test "$(_cogit_commands | grep '^uns')" = "$(printf 'unsave\\nunshelve')"
    ''',
}


def check_diff_cases(home):
    # Keep the same saved note while varying working bytes and revision validity.
    for case, contents, args, expected, error in [
        ('matching', 'base', 'main', '', None),
        ('modified', 'edited', 'main', 'M\tnote', None),
        ('conflicting flags', 'edited', 'main --cached', None, 'cannot be used with'),
        ('unknown', 'edited', 'absent', None, 'missing ref'),
    ]:
        if error:
            check = f'''
                if cogit diff {args} --name-status > "$out" 2> "$HOME/error"; then exit 1; fi
                grep -F '{error}' "$HOME/error"
                test ! -s "$out"
            '''
        else:
            check = f'''
                cogit diff {args} --name-status > "$out"
                test "$(cat "$out")" = '{expected}'
                g diff {args} --name-status > "$HOME/git.diff"
                cmp "$out" "$HOME/git.diff"
            '''
        run(home, 'diff-' + case, INIT, BASE, f'''
            tip=$(g rev-parse HEAD)
            echo {contents} > note
            {check}
            test "$(g rev-parse HEAD)" = "$tip"
            test "$(g show :note)" = base
            test "$(cat note)" = {contents}
            echo 'PASS diff: {case}; HEAD, index and working bytes preserved'
        ''')


def check_guides(binary, *, zsh=True):
    blocks = examples()
    print(f'Checking guides with {binary}', flush=True)
    with tempfile.TemporaryDirectory(prefix='cogit-guides-') as scratch:
        home = Path(scratch).resolve()
        tools = home / 'target/debug'
        tools.mkdir(parents=True)
        (tools / 'cogit').symlink_to(binary)
        # The caller has already built the CLI. Run the rest of the setup verbatim.
        setup = blocks['README'][0][1].removeprefix('cargo build --locked\n')
        course = [step for name, checks in COURSE.items() for step in steps(blocks, name, checks)]
        run(home, 'course', 'cd "$HOME"', setup,
            'test "$PWD" = "$practice"; test "${PWD%/*}" = "$HOME"',
            'echo "PASS README.md sh 1 (prebuilt; no cargo build)"', *course)
        check_diff_cases(home)
        for name, checks in EXERCISES.items():
            commands = steps(blocks, name, checks)
            if name == 'operations':
                setups = ['', 'parent=$(cogit rev main); echo edit >> note; tip=$(cogit save Edit)',
                          'echo edit >> note']
                for i, (prep, step) in enumerate(zip(setups, commands, strict=True), 1):
                    run(home, f'operations-{i}', INIT, BASE, prep, step)
            else:
                run(home, name, 'cogit init' if name == 'config' else INIT, *commands)
        # The extra check.md exercise needs an untracked note, unlike the course.
        run(home, 'unreferenced', INIT, r'''
            printf 'not saved or picked\n' > note
            unused=$(cogit hash -w note)
            test "$unused" = "$(g hash-object note)"
            expect_empty cogit ls-files
            echo "Unreferenced blob $unused: cogit check"
            cogit check > "$out"
            cat "$out"
            grep -q '^OK' "$out"
            if contains "$unused"; then exit 1; fi
            echo 'cogit check --full'
            cogit check --full > "$out"
            cat "$out"
            grep -q '^OK' "$out"
            line "unreferenced blob $unused"
            g fsck --full --strict
            echo 'PASS check.md: only --full reported the unreferenced blob'
        ''')
        run(home, 'recovery', INIT, BASE, '''
            expect_empty cogit status
            cogit ls-files --stage > "$out"
            g ls-files --stage > "$HOME/git.index"
            cmp "$out" "$HOME/git.index"
            cogit log --oneline | grep Base
            cogit check
            g fsck --full
            echo 'PASS recovery.md verification only (no interruption or journal)'
        ''')
        for shell, block in blocks['cli']:
            if shell == 'zsh' and not zsh:
                print('SKIP cli.md zsh: install Zsh to run the completion example')
                continue
            run(home, shell, 'cogit help restore > "$out"', 'cogit restore --help > "$HOME/help"',
                'test -s "$out"', 'cmp "$out" "$HOME/help"',
                block, COMPLETION[shell], f'echo "PASS cli.md {shell}: unsave unshelve"', shell=shell)
    if home.exists():
        raise SystemExit('temporary HOME not cleaned')
    print('PASS temporary HOME removed')


if __name__ == '__main__':
    binary = Path(os.environ.get('COGIT_TEST_BINARY', ROOT / 'target/debug/cogit'))
    check_guides(binary.resolve(strict=True))
