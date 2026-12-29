"""Measure the extra durability boundary without changing the shipping writer.

Build a disposable copy with two measured policies for the HEAD + branch pair.
Both perform both writes and both syncs. The concurrent alternative is a
performance control, not a crash-consistency or error-propagation model.
"""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from save_cost.run import Fixture, measure

ROOT = Path(__file__).resolve().parents[1]
LOOP = '''        for file in files {
            append_line(file, &line)?;
        }'''
EXPERIMENT = '''        let parallel = std::env::var_os("LAB_PARALLEL").is_some();
        let start = std::time::Instant::now();
        if parallel && files.len() == 2 {
            std::thread::scope(|scope| -> io::Result<()> {
                let first = scope.spawn(|| append_line(&files[0], &line));
                append_line(&files[1], &line)?;
                first.join().unwrap()
            })?;
        } else {
            for file in files { append_line(file, &line)?; }
        }
        eprintln!("COGIT_PROBE {}",serde_json::json!({"log_ns":start.elapsed().as_nanos(),"logs":files.len()}));'''


def run(tmp, baseline, current):
    for name in ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml']:
        shutil.copyfile(ROOT / name, tmp / name)
    shutil.copytree(ROOT / 'src', tmp / 'src')
    path = tmp / 'src/refs/reflog.rs'
    code = path.read_text()
    assert code.count(LOOP) == 1
    path.write_text(code.replace(LOOP, EXPERIMENT))
    subprocess.run(['cargo', 'build', '--release', '--offline', '--locked', '-j', '2',
                    '--target-dir', str(tmp / 'target')], cwd=tmp, check=True)
    meter = tmp / 'target/release/cogit'
    for n in (100, 1000):
        home = tmp / str(n)
        home.mkdir()
        f = Fixture(home, baseline)
        f.seed(n, 'normal')
        f.modify(1, 'normal')
        labels = ['baseline', 'current', 'serial', 'parallel']
        for repeat in range(9):
            for label in labels[repeat % 4:] + labels[:repeat % 4]:
                exe = {'baseline': baseline, 'current': current}.get(label, meter)
                env = dict(f.env)
                if label == 'parallel':
                    env['LAB_PARALLEL'] = '1'
                row, out = measure(f, exe, ['save', 'measure', *f.selected], env)
                assert row['code'] == 0 and out == f.expected, row
                if exe == meter:
                    assert row['probe']['logs'] == 2
                if exe != baseline:
                    for log in ['HEAD', 'refs/heads/main']:
                        line = (f.meta / 'logs' / log).read_bytes().splitlines()[-1]
                        assert line.split()[:2] == [f.base, f.expected]
                f.check_reset(True)
                print(json.dumps(dict(n=n, iteration=repeat, case=label, **row)), flush=True)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(prefix='cogit-log-cost-') as d:
        run(Path(d), *(Path(p).resolve(strict=True) for p in sys.argv[1:]))
    assert not Path(d).exists()
