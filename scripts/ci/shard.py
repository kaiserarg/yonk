#!/usr/bin/env python3
"""Run one part of the workspace's tests, so that several machines share them.

    python3 scripts/ci/shard.py 2/4     # the second of four parts

Every part lists all tests and takes each fourth name, so the parts together are exactly
`cargo test --workspace`, whatever is added. The tests of one program still run in one process.
A part fails when fewer tests ran than it has.
"""
from __future__ import annotations

import re
import subprocess
import sys

CARGO = ["cargo", "test", "--workspace", "--locked"]


def names(listing: str) -> list[str]:
    """The tests in what `--list` printed, each once: a name in two programs runs in both."""
    return sorted({m[1] for m in re.finditer(r"(?m)^(.+): test$", listing)})


def part(tests: list[str], which: str) -> list[str]:
    n, of = (int(x) for x in which.split("/"))
    if not 1 <= n <= of:
        raise SystemExit(f"shard: there is no part {which}")
    return tests[n - 1::of]


def ran(output: str) -> int:
    return sum(int(a) + int(b) + int(c) for a, b, c in
               re.findall(r"(?m)^test result: \S+ (\d+) passed; (\d+) failed; (\d+) ignored", output))


def main(which: str) -> int:
    subprocess.run([*CARGO, "--no-run"], check=True)
    listing = subprocess.run([*CARGO, "--", "--list"], check=True, stdout=subprocess.PIPE, text=True).stdout
    tests = names(listing)
    mine = part(tests, which)
    if not mine:
        raise SystemExit("shard: no tests were found")
    print(f"shard {which}: {len(mine)} of {len(tests)} tests", flush=True)
    # --no-fail-fast, so that one run names everything that fails.
    run = subprocess.Popen([*CARGO, "--no-fail-fast", "--", "--exact", *mine], stdout=subprocess.PIPE, text=True, errors="replace")
    seen = []
    for line in run.stdout:
        seen.append(line)
        if not re.match(r"test .* \.\.\. ok$", line):
            print(line, end="", flush=True)
    code = run.wait()
    if code == 0 and ran("".join(seen)) < len(mine):
        print(f"shard: only {ran(''.join(seen))} of {len(mine)} tests ran")
        return 1
    return code


if __name__ == "__main__":
    if len(sys.argv) != 2 or not re.fullmatch(r"\d+/\d+", sys.argv[1]):
        sys.exit(__doc__)
    sys.exit(main(sys.argv[1]))
