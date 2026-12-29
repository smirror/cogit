"""Screen independent blob generation. Times are not CLI save times."""

import argparse
import json
import random
import shutil
import statistics
import subprocess
import tempfile
from pathlib import Path

from run import Fixture, measure

ROOT = Path(__file__).resolve().parents[2]


def main(output):
    release = ROOT / "target/release"
    with (
        tempfile.TemporaryDirectory(prefix="save-kernel-") as tmp,
        output.open("x") as log,
    ):
        source = Path(tmp)
        for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]:
            shutil.copyfile(ROOT / name, source / name)
        shutil.copytree(ROOT / "src", source / "src")
        (source / "src/bin").mkdir(exist_ok=True)
        shutil.copyfile(
            Path(__file__).with_suffix(".rs"), source / "src/bin/generate.rs"
        )
        subprocess.run(
            [
                "cargo",
                "build",
                "--locked",
                "--offline",
                "--release",
                "--bin",
                "generate",
                "--target-dir",
                str(source / "target"),
            ],
            cwd=source,
            check=True,
        )
        bench = source / "target/release/generate"
        for count in [1, 32, 256]:
            data = random.Random(12).randbytes(4096 * count)
            times = {1: [], 2: []}
            for i in range(6):
                for workers in [1, 2] if i % 2 == 0 else [2, 1]:
                    with tempfile.TemporaryDirectory(dir=tmp) as d:
                        f = Fixture(Path(d), release / "cogit")
                        for j in range(count):
                            (f.work / f"f{j}").write_bytes(
                                data[j * 4096 : (j + 1) * 4096]
                            )
                        row, out = measure(f, bench, [str(count), str(workers)])
                        assert not row["code"], row
                        assert len(list((f.meta / "objects").glob("??/*"))) == count
                        row.update(
                            workers=workers,
                            count=count,
                            iteration=i,
                            kernel_ns=int(out),
                        )
                        print(json.dumps(row), file=log, flush=True)
                        if i:
                            times[workers].append(int(out))
            print(
                count,
                {k: round(statistics.median(v) / 1e6, 3) for k, v in times.items()},
                "ms",
            )
    assert not Path(tmp).exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    main(parser.parse_args().output)
