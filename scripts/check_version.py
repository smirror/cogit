"""Check the release contract locally or in CI (Python 3.11+). Never publishes."""
import argparse
from datetime import date
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/debug/cogit')
    parser.add_argument('--feature-from', help='previous release, e.g. v0.2.1')
    parser.add_argument('--tag', help='expected tag to publish')
    args = parser.parse_args()
    manifest = tomllib.loads((ROOT / 'Cargo.toml').read_text())['package']
    version = manifest['version']
    lock = tomllib.loads((ROOT / 'Cargo.lock').read_text())['package']
    require([p['version'] for p in lock if p['name'] == manifest['name']] == [version],
            'Cargo.lock does not match Cargo.toml')
    if args.feature_from:
        previous = re.fullmatch(r'v(\d+)\.(\d+)\.\d+', args.feature_from)
        require(previous, 'expected --feature-from vMAJOR.MINOR.PATCH')
        expected = f'{previous[1]}.{int(previous[2]) + 1}.0'
        require(version == expected, f'feature after {args.feature_from} needs {expected}')
    if args.tag:
        require(args.tag == 'v' + version, 'tag does not match Cargo.toml')
    changes = (ROOT / 'CHANGELOG.md').read_text()
    sections = re.split(r'^## ', changes, flags=re.MULTILINE)[1:]
    require(sections, 'missing changelog')
    heading, _, body = sections[0].partition('\n')
    prefix = f'{version} — '
    require(heading.startswith(prefix) and body.strip(), f'missing notes for {version}')
    date.fromisoformat(heading.removeprefix(prefix))
    require(not any(s.startswith(prefix) for s in sections[1:]), 'duplicate release notes')
    if args.feature_from:
        require(len(sections) > 1 and sections[1].startswith(args.feature_from[1:] + ' — '),
                'previous release is missing or out of order')
    output = subprocess.check_output([args.binary.resolve(strict=True), '--version'], text=True)
    require(output.strip() == f'cogit {version}', f'unexpected CLI version: {output!r}')
    print(f'PASS v{version}: manifest, lockfile, changelog and CLI')


if __name__ == '__main__':
    main()
