#!/usr/bin/env python3
"""Fail when a criterion bench slowed down past the speed budget.

Usage:
    check_regression.py [--threshold PCT] [--criterion-dir DIR] BASELINE CANDIDATE
    check_regression.py --self-test

`cargo bench -p yonk-core -- --save-baseline NAME` stores every bench's
estimates under `target/criterion/<bench id>/NAME/estimates.json`. This script
compares the median time of each bench in CANDIDATE against BASELINE and exits
1 if any bench is slower by more than the threshold.

Threshold: 25% by default (override with --threshold or the
PERF_THRESHOLD_PCT environment variable). Shared CI runners swing by 5 to 15%
between runs even on the same machine; 25% stays clear of that noise while
still catching the regressions that matter (an accidental re-parse, a
quadratic loop), which slow a stage by 2x or more. Comparing medians, not
means, keeps one descheduled sample from failing the check.

A bench present in only one baseline is reported but never fails the check,
so adding or renaming a bench doesn't break CI.

Standard library only; no network.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import tempfile
from pathlib import Path

DEFAULT_THRESHOLD_PCT = 25.0


def load_medians(criterion_dir: Path, baseline: str) -> dict[str, float]:
    """Bench id -> median time in ns, for every bench saved under `baseline`."""
    medians: dict[str, float] = {}
    for est in sorted(criterion_dir.rglob(f"{baseline}/estimates.json")):
        bench_dir = est.parent.parent
        bench_id = bench_dir.relative_to(criterion_dir).as_posix()
        try:
            data = json.loads(est.read_text())
            medians[bench_id] = float(data["median"]["point_estimate"])
        except (OSError, ValueError, KeyError, TypeError) as err:
            raise SystemExit(f"error: cannot read {est}: {err}")
    return medians


def compare(
    base: dict[str, float], cand: dict[str, float], threshold_pct: float
) -> tuple[list[str], list[str]]:
    """Return (report lines, ids of benches that regressed past the threshold)."""
    lines: list[str] = []
    failed: list[str] = []
    width = max((len(k) for k in base.keys() | cand.keys()), default=0)
    for bench_id in sorted(base.keys() | cand.keys()):
        b, c = base.get(bench_id), cand.get(bench_id)
        if b is None or c is None:
            which = "candidate" if b is None else "baseline"
            lines.append(f"  {bench_id:<{width}}  only in {which}, skipped")
            continue
        if b <= 0:
            lines.append(f"  {bench_id:<{width}}  baseline time is {b}, skipped")
            continue
        change = (c - b) / b * 100.0
        bad = change > threshold_pct
        mark = "REGRESSED" if bad else "ok"
        lines.append(
            f"  {bench_id:<{width}}  {fmt_ns(b):>10} -> {fmt_ns(c):>10}  "
            f"{change:+7.1f}%  {mark}"
        )
        if bad:
            failed.append(bench_id)
    return lines, failed


def fmt_ns(ns: float) -> str:
    for unit, scale in (("s", 1e9), ("ms", 1e6), ("us", 1e3)):
        if ns >= scale:
            return f"{ns / scale:.2f} {unit}"
    return f"{ns:.0f} ns"


def run(argv: list[str]) -> int:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("baseline", nargs="?")
    p.add_argument("candidate", nargs="?")
    p.add_argument(
        "--threshold",
        type=float,
        default=float(os.environ.get("PERF_THRESHOLD_PCT", DEFAULT_THRESHOLD_PCT)),
        help="max allowed median slowdown, in percent (default %(default)s)",
    )
    p.add_argument("--criterion-dir", type=Path, default=Path("target/criterion"))
    p.add_argument("--self-test", action="store_true", help="run the unit tests")
    args = p.parse_args(argv)

    if args.self_test:
        return self_test()
    if not args.baseline or not args.candidate:
        p.error("BASELINE and CANDIDATE are required")

    base = load_medians(args.criterion_dir, args.baseline)
    cand = load_medians(args.criterion_dir, args.candidate)
    if not base or not cand:
        print(
            f"error: no estimates for baseline {args.baseline!r} or candidate "
            f"{args.candidate!r} under {args.criterion_dir}",
            file=sys.stderr,
        )
        return 2
    lines, failed = compare(base, cand, args.threshold)
    print(f"median time, {args.baseline} -> {args.candidate} (threshold +{args.threshold:g}%)")
    print("\n".join(lines))
    if failed:
        print(
            f"\nFAIL: {len(failed)} bench(es) slowed by more than "
            f"{args.threshold:g}%: {', '.join(failed)}"
        )
        return 1
    print(f"\nOK: no bench slowed by more than {args.threshold:g}%")
    return 0


def self_test() -> int:
    """Table-driven checks of the comparison, on synthetic criterion output."""
    import unittest

    def write(root: Path, bench_id: str, baseline: str, median: float) -> None:
        d = root / bench_id / baseline
        d.mkdir(parents=True, exist_ok=True)
        (d / "estimates.json").write_text(
            json.dumps({"median": {"point_estimate": median}, "mean": {"point_estimate": 1}})
        )

    class Tests(unittest.TestCase):
        def test_threshold_table(self) -> None:
            # (baseline ns, candidate ns, threshold %, expected exit code)
            cases = [
                (100.0, 100.0, 25.0, 0),  # unchanged
                (100.0, 60.0, 25.0, 0),  # faster
                (100.0, 125.0, 25.0, 0),  # exactly at the threshold passes
                (100.0, 126.0, 25.0, 1),  # just past it fails
                (100.0, 300.0, 25.0, 1),  # 3x slower fails
                (100.0, 115.0, 10.0, 1),  # custom threshold
            ]
            for b, c, t, want in cases:
                with self.subTest(b=b, c=c, t=t), tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    write(root, "merge/go/small", "base", b)
                    write(root, "merge/go/small", "head", c)
                    write(root, "parse/go/small", "base", 50.0)
                    write(root, "parse/go/small", "head", 50.0)
                    got = run(
                        ["--criterion-dir", tmp, "--threshold", str(t), "base", "head"]
                    )
                    self.assertEqual(got, want)

        def test_one_regression_among_many_fails(self) -> None:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                for i in range(5):
                    write(root, f"parse/python/b{i}", "base", 10.0)
                    write(root, f"parse/python/b{i}", "head", 10.0)
                write(root, "parse/python/b3", "head", 20.0)
                self.assertEqual(run(["--criterion-dir", tmp, "base", "head"]), 1)

        def test_added_or_removed_bench_does_not_fail(self) -> None:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                write(root, "match/ts/small", "base", 10.0)
                write(root, "match/ts/small", "head", 10.0)
                write(root, "match/ts/old", "base", 10.0)
                write(root, "match/ts/new", "head", 1e9)
                self.assertEqual(run(["--criterion-dir", tmp, "base", "head"]), 0)

        def test_missing_estimates_is_an_error_not_a_pass(self) -> None:
            with tempfile.TemporaryDirectory() as tmp:
                write(Path(tmp), "merge/go/small", "base", 10.0)
                self.assertEqual(run(["--criterion-dir", tmp, "base", "head"]), 2)

        def test_corrupt_estimates_is_an_error(self) -> None:
            with tempfile.TemporaryDirectory() as tmp:
                d = Path(tmp) / "merge/go/small/base"
                d.mkdir(parents=True)
                (d / "estimates.json").write_text("{not json")
                with self.assertRaises(SystemExit):
                    run(["--criterion-dir", tmp, "base", "head"])

        def test_env_threshold(self) -> None:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                write(root, "merge/go/small", "base", 100.0)
                write(root, "merge/go/small", "head", 140.0)
                os.environ["PERF_THRESHOLD_PCT"] = "50"
                try:
                    self.assertEqual(run(["--criterion-dir", tmp, "base", "head"]), 0)
                finally:
                    del os.environ["PERF_THRESHOLD_PCT"]

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(Tests)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    sys.exit(run(sys.argv[1:]))
