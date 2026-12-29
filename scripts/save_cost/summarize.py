"""Derive medians and nearest-rank p95s from run.py records; no trimming."""

import argparse
import json
from math import ceil
from pathlib import Path
from statistics import median


def describe(values):
    values = sorted(values)
    return {
        "p50": median(values),
        "p95": values[ceil(0.95 * len(values)) - 1],
        "min": values[0],
        "max": values[-1],
    }


def read(root, *names):
    return [
        json.loads(line)
        for name in names
        for line in (root / (name + ".jsonl")).read_text().splitlines()
    ]


def summarize(root):
    plain = read(root, "main-forward", "main-reverse")
    probes = read(root, "main-probes")
    controls = read(root, "controls", "all")
    groups = {}
    for row in plain + probes + controls + read(root, "meter-pairs"):
        assert row["observed_worktree"] == row["native_worktree"]
        assert row["n"] == row["native_worktree"]["files"]
    for row in plain + probes + controls:
        key = f"{row['n']}-{row['k']}-{row['shape']}"
        groups.setdefault(key, {}).setdefault(row["binary"], []).append(row)
    assert len(groups) == 10
    for key, group in groups.items():
        assert set(group) == {"base", "final", "base-meter", "final-meter"}
        assert (
            len({(r["expected"], r["tree"]) for rows in group.values() for r in rows})
            == 1
        )
        for name, rows in list(group.items()):
            measured = name.endswith("-meter")
            initial = [r for r in rows if not r["iteration"]]
            samples = [r for r in rows if r["iteration"]]
            primary = key.endswith("-1-normal")
            assert len(samples) == ((10 if measured else 20) if primary else 5)
            assert len(initial) == (2 if primary and not measured else 1)
            metrics = {
                "wall_ms": lambda r: r["wall_ns"] / 1e6,
                "cpu_ms": lambda r: r["cpu_ns"] / 1e6,
                "rss_MiB": lambda r: r["rss_bytes"] / 2**20,
            }

            def total(r, keys):
                return sum(r["probe"].get(k, 0) for k in keys)

            if measured:
                metrics.update(
                    hold_ms=lambda r: r["probe"]["hold_ns"] / 1e6,
                    acquire_us=lambda r: r["probe"]["acquire_ns"] / 1e3,
                    head_response_ms=lambda r: (
                        (r["probe"]["response"] - r["probe"]["head_start"]) / 1e6
                    ),
                    read_bytes=lambda r: total(
                        r, ["index_read_bytes", "loose_read_bytes", "work_bytes"]
                    ),
                    write_bytes=lambda r: total(
                        r,
                        [
                            "index_write_bytes",
                            "loose_write_bytes",
                            "journal_bytes",
                            "operation_bytes",
                        ],
                    ),
                )
                for k in [
                    "work_reads",
                    "blob_reads",
                    "duplicate_blob_reads",
                    "blob_inflated_bytes",
                    "tree_reads",
                    "tree_attempts",
                    "blob_attempts",
                    "new_trees",
                    "new_blobs",
                    "new_commits",
                    "attempts",
                    "acquired",
                ]:
                    metrics[k] = lambda r, k=k: r["probe"].get(k, 0)
                for r in rows:
                    assert r["new_objects"] == total(
                        r, ["new_trees", "new_blobs", "new_commits"]
                    )
            group[name] = {
                "n": len(samples),
                "first_ms": [r["wall_ns"] / 1e6 for r in initial],
                **{k: describe([fn(r) for r in samples]) for k, fn in metrics.items()},
            }
        for metric in ["wall_ms", "cpu_ms", "rss_MiB"]:
            base = group["base"][metric]["p50"]
            final = group["final"][metric]["p50"]
            limit = max(0.1 * base, 10) if metric == "wall_ms" else 0.2 * base
            if final > base + limit:
                print("investigate", key, metric, base, final)
        if key == "100000-1-normal":
            for metric, suffix in [("wall_ms", ""), ("hold_ms", "-meter")]:
                for rank in ["p50", "p95"]:
                    ratio = (
                        group["final" + suffix][metric][rank]
                        / group["base" + suffix][metric][rank]
                    )
                    print(
                        metric,
                        rank,
                        f"{(1 - ratio) * 100:.2f}% reduction",
                        f"{1 / ratio:.2f}x",
                    )
                    assert ratio <= (0.85 if rank == "p50" else 1.10)
    return groups


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    args = parser.parse_args()
    report = summarize(args.results)
    (args.results / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    for key, g in report.items():
        print(key)
        for b in ["base", "final"]:
            p = g[b + "-meter"]
            d = g[b]
            print(
                b,
                *(round(d[k]["p50"], 1) for k in ["wall_ms", "cpu_ms", "rss_MiB"]),
                round(d["wall_ms"]["p95"], 1),
                *(
                    round(p[k]["p50"], 3)
                    for k in [
                        "hold_ms",
                        "acquire_us",
                        "blob_reads",
                        "tree_attempts",
                        "new_trees",
                    ]
                ),
                *(round(p[k]["p50"] / 2**20, 2) for k in ["read_bytes", "write_bytes"]),
            )
