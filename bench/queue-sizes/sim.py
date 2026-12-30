#!/usr/bin/env python3
"""Simulate how `yonk queue run` spends test runs and keeps pull requests waiting.

The rules are those of crates/yonk-core/src/queue/engine.rs; with more than one
run at once, those of the "train" design (see README.md, which also lists what
is left out). Time is counted in test runs: every run takes 1. Python standard
library only.

    python3 bench/queue-sizes/sim.py            # print the tables
    python3 bench/queue-sizes/sim.py --write    # put them in README.md
"""

import argparse
import math
import random
import sys
from dataclasses import dataclass, field
from pathlib import Path

RATES = (1, 3, 5, 10, 15)  # percent of pull requests that are broken
BATCHES = (1, 2, 4, 8)
PARALLEL = (1, 2, 4, 8)
LOADS = (0.5, 2.0)  # pull requests arriving per test run
SEEDS = range(1, 11)
PRS = 2000  # per seed
RETRIES = 1  # the default of `queue run --retries`
BEHIND = 100  # more waiting than this at the last arrival: the queue fell behind


@dataclass(eq=False)
class Slot:
    """A batch of the train. The first slot is built on main."""

    prs: tuple
    ends: float = 0.0  # when its run ends
    state: str = "running"  # running, passed or failed
    retries: int = 0  # still to use
    main: bool = False  # its PR failed: the run is, or was, the one of main


@dataclass
class Result:
    runs: int = 0  # test commands started, cancelled ones included
    landed: dict = field(default_factory=dict)  # pr -> time it landed
    ejected: dict = field(default_factory=dict)  # pr -> time it was sent back
    log: list = field(default_factory=list)  # (start, kind, prs) of every run
    backlog: int = 0  # neither landed nor sent back when the last PR arrived
    peak: int = 0  # most runs at once


def simulate(arrivals, broken, max_batch, parallel=1, retries=RETRIES):
    """Run PR i, queued at `arrivals[i]` (ascending), until the queue is empty.
    A PR in `broken` fails every run it is part of; every other run passes."""
    result = Result()
    queue = []  # PRs neither landed nor sent back, in order of arrival
    splits = []  # halves of failed batches, the next one first
    train = []
    main_tested = False  # whether the current main has passed its own run
    arrived = 0
    now = 0.0

    def start(slot, kind="batch"):
        slot.ends = now + 1
        result.runs += 1
        result.log.append((now, kind, slot.prs))

    def next_batch(taken):
        for split in splits:
            live = tuple(pr for pr in split if pr not in taken)
            if live:
                return live
        batch = []
        for pr in queue:
            if len(batch) == max_batch:
                break
            if pr not in taken:
                batch.append(pr)
        return tuple(batch)

    def forget(prs):
        for pr in prs:
            queue.remove(pr)
        splits[:] = [s for s in ([p for p in s if p not in prs] for s in splits) if s]

    def judge():
        """Act on the verdict of the first slot, the only one built on main."""
        nonlocal main_tested
        while train and train[0].state != "running":
            head = train[0]
            if head.state == "passed":
                train.pop(0)
                for pr in head.prs:
                    result.landed[pr] = now
                forget(head.prs)
                main_tested = False  # a new main
            elif head.state == "failed" and len(head.prs) > 1:
                train.pop(0)
                half = len(head.prs) // 2
                splits[:] = [s for s in splits if not set(s) & set(head.prs)]
                splits[:0] = [list(head.prs[:half]), list(head.prs[half:])]
            elif head.state == "failed" and not main_tested:
                # Before the PR is blamed, main must pass without it.
                head.main = True
                head.state = "running"
                start(head, "main")
            else:
                train.pop(0)
                result.ejected[head.prs[0]] = now
                forget(head.prs)

    while True:
        # Runs that end now, then the PRs that arrive now, then new runs.
        for slot in list(train):
            if slot not in train or slot.state != "running" or slot.ends > now:
                continue
            if slot.main:  # main passed: it is never broken here
                main_tested = True
                slot.state = "failed"
            elif not broken.intersection(p for s in train[: train.index(slot) + 1] for p in s.prs):
                slot.state = "passed"
            elif len(slot.prs) == 1 and slot.retries:
                slot.retries -= 1
                start(slot, "retry")
            else:
                slot.state = "failed"
                del train[train.index(slot) + 1 :]  # nothing on top of it can land
        judge()
        while arrived < len(arrivals) and arrivals[arrived] <= now:
            queue.append(arrived)
            arrived += 1
            if arrived == len(arrivals):
                result.backlog = len(queue)
        # Nothing is built on a slot that can't land.
        while len(train) < parallel and not any(s.state == "failed" or s.main for s in train):
            prs = next_batch({p for s in train for p in s.prs})
            if not prs:
                break
            slot = Slot(prs, retries=retries if len(prs) == 1 else 0)
            train.append(slot)
            start(slot)
        result.peak = max(result.peak, sum(s.state == "running" for s in train))

        times = [s.ends for s in train if s.state == "running"]
        if arrived < len(arrivals):
            times.append(arrivals[arrived])
        if not times:
            return result
        now = min(times)


def workload(seed, rate, load, prs=PRS):
    """Arrival times and broken PRs. The same seed gives the same pull requests
    whatever the batch size and number of runs at once."""
    times = random.Random(f"arrivals {seed}")
    fate = random.Random(f"broken {seed}")
    arrivals, now = [], 0.0
    for _ in range(prs):
        now += times.expovariate(load)
        arrivals.append(now)
    broken = {pr for pr in range(prs) if fate.random() * 100 < rate}
    return arrivals, broken


def percentile(sorted_values, q):
    """Nearest rank."""
    return sorted_values[max(0, math.ceil(q * len(sorted_values) / 100) - 1)]


@dataclass(frozen=True)
class Cell:
    runs: float  # test runs per landed PR
    p50: float  # waits from queued to landed, in test runs
    p90: float
    behind: bool


def measure(rate, load, max_batch, parallel, seeds=SEEDS, prs=PRS):
    runs = landed = 0
    waits, behind = [], False
    for seed in seeds:
        arrivals, broken = workload(seed, rate, load, prs)
        r = simulate(arrivals, broken, max_batch, parallel)
        runs += r.runs
        landed += len(r.landed)
        waits.extend(t - arrivals[pr] for pr, t in r.landed.items())
        behind = behind or r.backlog > BEHIND
    waits.sort()
    return Cell(runs / landed, percentile(waits, 50), percentile(waits, 90), behind)


def best(cells):
    """The setting to use: of those that keep up and have a p90 wait within 10%
    of the lowest, the one with the fewest runs."""
    keeping = {k: c for k, c in cells.items() if not c.behind} or cells
    limit = min(c.p90 for c in keeping.values()) * 1.1
    return min(
        (k for k, c in keeping.items() if c.p90 <= limit),
        key=lambda k: (keeping[k].runs, keeping[k].p90, k[1], k[0]),
    )


def cheapest(cells):
    """The fewest runs per landed PR among the settings that keep up."""
    keeping = {k: c for k, c in cells.items() if not c.behind} or cells
    return min(keeping, key=lambda k: (keeping[k].runs, keeping[k].p90, k[1], k[0]))


def report(results):
    """Markdown tables from {(load, rate): {(batch, parallel): Cell}}."""
    out = []
    loads = sorted({load for load, _ in results})
    rates = sorted({rate for _, rate in results})

    def describe(cells, key):
        c = cells[key]
        note = " (falls behind)" if c.behind else ""
        return f"batch {key[0]}, {key[1]} at once: {c.runs:.2f} runs, p90 {c.p90:.1f}{note}"

    out += ["## Best setting", ""]
    out += ["| Arrivals per run | Broken | Best | Fewest runs |", "| --- | --- | --- | --- |"]
    for load in loads:
        for rate in rates:
            cells = results[load, rate]
            out.append(
                f"| {load:g} | {rate}% | {describe(cells, best(cells))} "
                f"| {describe(cells, cheapest(cells))} |"
            )
    for load in loads:
        out += ["", f"## {load:g} pull requests arriving per test run", ""]
        out += ["Each cell: runs per landed pull request / median wait / p90 wait."]
        for rate in rates:
            cells = results[load, rate]
            batches = sorted({b for b, _ in cells})
            parallels = sorted({p for _, p in cells})
            out += ["", f"### {rate}% broken", ""]
            out.append("| Batch | " + " | ".join(f"{p} at once" for p in parallels) + " |")
            out.append("| --- |" + " --- |" * len(parallels))
            for b in batches:
                row = []
                for p in parallels:
                    c = cells[b, p]
                    wait = "falls behind" if c.behind else f"{c.p50:.1f} / {c.p90:.1f}"
                    row.append(f"{c.runs:.2f} / {wait}")
                out.append(f"| {b} | " + " | ".join(row) + " |")
    return "\n".join(out) + "\n"


MARK = "<!-- results: written by sim.py --write -->\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--write", action="store_true", help="put the tables in README.md")
    args = parser.parse_args(argv)
    results = {
        (load, rate): {
            (b, p): measure(rate, load, b, p) for b in BATCHES for p in PARALLEL
        }
        for load in LOADS
        for rate in RATES
    }
    text = report(results)
    if args.write:
        readme = Path(__file__).with_name("README.md")
        head = readme.read_text().split(MARK)[0]
        readme.write_text(head + MARK + "\n" + text)
    else:
        sys.stdout.write(text)


if __name__ == "__main__":
    main()
