#!/usr/bin/env python3
"""Simulate how `yonk queue run` spends test runs and keeps pull requests waiting.

The rules are those of crates/yonk-core/src/queue/engine.rs; with more than one
run at once, those of the "train" design (see README.md, which also lists what
is left out). Time is counted in test runs: every run takes 1. Python standard
library only.

    python3 bench/queue-sizes/sim.py            # print the tables
    python3 bench/queue-sizes/sim.py --write    # put them in README.md

With --skip-ahead it compares the train's landing rule with another one (a batch
that passes also lands the batches it was built on), with flaky runs and pull
requests that a later one repairs; --write then also writes skip-ahead.csv.
"""

import argparse
import math
import random
import sys
from concurrent.futures import ProcessPoolExecutor
from dataclasses import dataclass, field, fields
from pathlib import Path

RATES = (1, 3, 5, 10, 15)  # percent of pull requests that are broken
BATCHES = (1, 2, 4, 8)
PARALLEL = (1, 2, 4, 8)
LOADS = (0.5, 2.0)  # pull requests arriving per test run
SEEDS = range(1, 11)
PRS = 2000  # per seed
RETRIES = 1  # the default of `queue run --retries`
BEHIND = 100  # more waiting than this at the last arrival: the queue fell behind

# The --skip-ahead comparison.
SKIP_RATES = (1, 5, 10)
FLAKY = (0, 2, 5)  # percent of test runs that fail by chance
SKIP_PARALLEL = (2, 4, 8)
SKIP_BATCHES = (1, 4)
SKIP_SEEDS = range(1, 31)
REPAIRED = 20  # percent of the broken PRs that a later PR repairs
REACH = 3  # the repair is one of the next this many PRs that are not broken
# name: (skip_ahead, retries of a PR that fails alone)
RULES = {"in-order": (False, RETRIES), "skip-ahead": (True, RETRIES), "in-order-retries-2": (False, 2)}


@dataclass(eq=False)
class Slot:
    """A batch of the train. The first slot is built on main."""

    prs: tuple
    ends: float = 0.0  # when its run ends
    state: str = "running"  # running, passed or failed
    retries: int = 0  # still to use
    main: bool = False  # its PR failed: the run is, or was, the one of main
    main_retries: int = 0


@dataclass
class Result:
    runs: int = 0  # test commands started, cancelled ones included
    landed: dict = field(default_factory=dict)  # pr -> time it landed
    ejected: dict = field(default_factory=dict)  # pr -> time it was sent back
    log: list = field(default_factory=list)  # (start, kind, prs) of every run
    backlog: int = 0  # neither landed nor sent back when the last PR arrived
    peak: int = 0  # most runs at once
    order: list = field(default_factory=list)  # landed PRs as main has them
    red: int = 0  # commits on main that would fail their tests checked out alone


def simulate(
    arrivals,
    broken,
    max_batch,
    parallel=1,
    retries=RETRIES,
    skip_ahead=False,
    repairs={},
    flaky=0.0,
    chance=None,
):
    """Run PR i, queued at `arrivals[i]` (ascending), until the queue is empty.
    A PR in `broken` fails every run it is part of, unless the run also holds
    (or main already has) the PR `repairs` names for it. Every other run passes,
    except that any run fails with probability `flaky`, drawn from `chance`.

    With `skip_ahead`, a slot that passes lands itself and every slot before it,
    and a failed slot waits for the runs after it instead of cancelling them."""
    result = Result()
    queue = []  # PRs neither landed nor sent back, in order of arrival
    splits = []  # halves of failed batches, the next one first
    train = []
    main_tested = False  # whether the current main has passed its own run
    arrived = 0
    now = 0.0
    landed = set()
    unrepaired = set()  # broken PRs on main whose repair is not there yet

    def green(prs):
        """Whether main with these PRs on top passes its tests."""
        have = landed.union(prs)
        return all(pr in repairs and repairs[pr] in have for pr in broken.intersection(prs))

    def flaked():
        return flaky > 0 and chance.random() < flaky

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

    def land(prs):
        for pr in prs:
            result.landed[pr] = now
            result.order.append(pr)
            landed.add(pr)
            if pr in broken and repairs.get(pr) not in landed:
                unrepaired.add(pr)
            unrepaired.difference_update([b for b in unrepaired if repairs.get(b) == pr])
            result.red += bool(unrepaired)
        forget(prs)

    def drop_head():
        """Take the failed first slot out, and whatever is built on it."""
        del train[: len(train) if skip_ahead else 1]

    def judge():
        """Act on the verdict of the first slot, the only one built on main. With
        `skip_ahead`, a pass of a later slot lands the slots before it too."""
        nonlocal main_tested
        while train:
            head = train[0]
            last = 0
            if skip_ahead:
                last = max((i for i, s in enumerate(train) if s.state == "passed"), default=0)
            if train[last].state == "passed":
                prs = [pr for s in train[: last + 1] for pr in s.prs]
                del train[: last + 1]
                land(prs)
                main_tested = False  # a new main
            elif head.state == "running" or any(
                skip_ahead and s.state == "running" for s in train[1:]
            ):
                break  # a later run may still pass, and land the failed head
            elif head.state == "unproven":
                drop_head()  # main failed every try: nobody is blamed
            elif len(head.prs) > 1:
                drop_head()
                half = len(head.prs) // 2
                splits[:] = [s for s in splits if not set(s) & set(head.prs)]
                splits[:0] = [list(head.prs[:half]), list(head.prs[half:])]
            elif not main_tested:
                # Before the PR is blamed, main must pass without it.
                del train[1:]
                head.main = True
                head.main_retries = retries
                head.state = "running"
                start(head, "main")
            else:
                drop_head()
                result.ejected[head.prs[0]] = now
                forget(head.prs)

    while True:
        # Runs that end now, then the PRs that arrive now, then new runs.
        for slot in list(train):
            if slot not in train or slot.state != "running" or slot.ends > now:
                continue
            if slot.main:  # main is never broken here, but its run can flake
                if not flaked():
                    main_tested = True
                    slot.state = "failed"
                elif slot.main_retries:
                    slot.main_retries -= 1
                    start(slot, "main")
                else:
                    slot.state = "unproven"
            elif green([p for s in train[: train.index(slot) + 1] for p in s.prs]) and not flaked():
                slot.state = "passed"
            elif len(slot.prs) == 1 and slot.retries:
                slot.retries -= 1
                start(slot, "retry")
            else:
                slot.state = "failed"
                if not skip_ahead:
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


def repaired_by(seed, broken, prs=PRS, share=REPAIRED):
    """{broken PR: the later PR that repairs it}, for `share` percent of them."""
    rng = random.Random(f"repairs {seed}")
    repairs = {}
    for pr in sorted(broken):
        later = [p for p in range(pr + 1, min(prs, pr + 1 + 4 * REACH)) if p not in broken]
        if rng.random() * 100 < share and later:
            repairs[pr] = rng.choice(later[:REACH])
    return repairs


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


@dataclass(frozen=True)
class Totals:
    """One setting of the --skip-ahead comparison, over all seeds."""

    prs: int
    runs: int
    landed: int
    p50: float
    p95: float
    clean_sent_back: int  # sent back although they are not broken
    broken_sent_back: int
    broken_landed: int  # broken alone, repaired by a later PR, on main
    red: int  # commits on main that fail alone
    behind: int  # seeds in which the queue fell behind


def compare(rate, flaky, load, max_batch, parallel, rule, seeds=SKIP_SEEDS, prs=PRS):
    skip_ahead, retries = RULES[rule]
    runs = landed = clean = bad = bad_landed = red = behind = 0
    waits = []
    for seed in seeds:
        arrivals, broken = workload(seed, rate, load, prs)
        r = simulate(
            arrivals,
            broken,
            max_batch,
            parallel,
            retries,
            skip_ahead=skip_ahead,
            repairs=repaired_by(seed, broken, prs),
            flaky=flaky / 100,
            chance=random.Random(f"flaky {seed}"),
        )
        runs += r.runs
        landed += len(r.landed)
        clean += len(r.ejected.keys() - broken)
        bad += len(r.ejected.keys() & broken)
        bad_landed += len(r.landed.keys() & broken)
        red += r.red
        behind += r.backlog > BEHIND
        waits.extend(t - arrivals[pr] for pr, t in r.landed.items())
    waits.sort()
    return Totals(
        prs * len(seeds),
        runs,
        landed,
        percentile(waits, 50),
        percentile(waits, 95),
        clean,
        bad,
        bad_landed,
        red,
        behind,
    )


def study():
    """{(load, batch, broken %, flaky %, at once, rule): Totals}."""
    keys = [
        (load, b, rate, flaky, p, rule)
        for load in LOADS
        for b in SKIP_BATCHES
        for rate in SKIP_RATES
        for flaky in FLAKY
        for p in SKIP_PARALLEL
        for rule in RULES
    ]
    with ProcessPoolExecutor() as pool:
        args = [(rate, flaky, load, b, p, rule) for load, b, rate, flaky, p, rule in keys]
        return dict(zip(keys, pool.map(compare, *zip(*args))))


def skip_csv(results):
    names = [f.name for f in fields(Totals)]
    lines = [",".join(["load", "batch", "broken_pct", "flaky_pct", "at_once", "rule", *names])]
    for (load, b, rate, flaky, p, rule), t in results.items():
        row = [f"{load:g}", b, rate, flaky, p, rule, *(getattr(t, n) for n in names)]
        lines.append(",".join(f"{v:.3f}" if isinstance(v, float) else str(v) for v in row))
    return "\n".join(lines) + "\n"


def skip_report(results, max_batch=4):
    """One table per load: in order → skip-ahead in every cell. The third rule
    is only in the CSV."""
    out = []
    for load in sorted({k[0] for k in results}):
        out += ["", f"### {load:g} pull requests arriving per test run, batches of {max_batch}", ""]
        out.append(
            "| Broken | Flaky | At once | Runs per landed PR | Median wait | p95 wait "
            "| Sent back wrongly, per 1000 PRs | Red commits, per 1000 landed |"
        )
        out.append("| --- |" + " --- |" * 7)
        for key in results:
            if key[:2] != (load, max_batch) or key[5] != "in-order":
                continue
            a, b = results[key], results[(*key[:5], "skip-ahead")]
            rate, flaky, p = key[2:5]

            def wait(t, q):
                return "behind" if t.behind else f"{q:.1f}"

            out.append(
                f"| {rate}% | {flaky}% | {p} "
                f"| {a.runs / a.landed:.2f} → {b.runs / b.landed:.2f} "
                f"| {wait(a, a.p50)} → {wait(b, b.p50)} "
                f"| {wait(a, a.p95)} → {wait(b, b.p95)} "
                f"| {1000 * a.clean_sent_back / a.prs:.2f} → {1000 * b.clean_sent_back / b.prs:.2f} "
                f"| {1000 * a.red / a.landed:.2f} → {1000 * b.red / b.landed:.2f} |"
            )
    return "\n".join(out[1:]) + "\n"


SKIP_START = "<!-- skip-ahead: written by sim.py --skip-ahead --write -->\n"
SKIP_END = "<!-- skip-ahead: end -->\n"


MARK = "<!-- results: written by sim.py --write -->\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--write", action="store_true", help="put the tables in README.md")
    parser.add_argument(
        "--skip-ahead", action="store_true", help="compare the two landing rules instead"
    )
    args = parser.parse_args(argv)
    readme = Path(__file__).with_name("README.md")
    if args.skip_ahead:
        results = study()
        text = skip_report(results)
        if args.write:
            head, rest = readme.read_text().split(SKIP_START)
            tail = rest.split(SKIP_END)[1]
            readme.write_text(head + SKIP_START + "\n" + text + "\n" + SKIP_END + tail)
            readme.with_name("skip-ahead.csv").write_text(skip_csv(results))
        else:
            sys.stdout.write(text)
        return
    results = {
        (load, rate): {
            (b, p): measure(rate, load, b, p) for b in BATCHES for p in PARALLEL
        }
        for load in LOADS
        for rate in RATES
    }
    text = report(results)
    if args.write:
        head = readme.read_text().split(MARK)[0]
        readme.write_text(head + MARK + "\n" + text)
    else:
        sys.stdout.write(text)


if __name__ == "__main__":
    main()
