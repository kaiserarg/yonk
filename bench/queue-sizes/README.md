# Queue batch sizes and parallel runs

How batch size and the number of test runs at once change what a merge queue
spends and how long pull requests wait. **This is a simulation, not a
measurement**: the pull requests, their failures and their arrival times are
random numbers with fixed seeds.

```bash
python3 bench/queue-sizes/sim.py            # print the tables (about 20 s)
python3 bench/queue-sizes/sim.py --write    # put them below
python3 -m unittest discover -s bench/queue-sizes -v
```

## What is simulated

The rules of `crates/yonk-core/src/queue/engine.rs`:

- A batch takes the queued pull requests in order, up to `--max-batch`. It does
  not wait to fill.
- A failing batch splits in two halves, which run before anything else.
- A pull request that fails alone runs once more (`--retries 1`).
- Before it is sent back, main is tested, once for each state of main.

`yonk queue run` tests one batch at a time, so only the "1 at once" column is how
it works today. The other columns follow a design that is not built: each batch
is built on the one before it, they land in order, and when one fails, the runs
on top of it are cancelled. Cancelled runs count as test runs.

## The assumptions

- Every test run takes the same time, however large the batch, and runs at once
  do not slow each other. Building takes no time. **Waits are in test runs**: with
  10-minute tests, a wait of 3.0 is 30 minutes.
- Each pull request is broken with the given chance, on its own, and then fails
  every run it is part of. It is sent back and not fixed.
- No flaky tests, no broken main, no merge conflicts, no two pull requests that
  touch the same code, no quick check, no urgent pull requests. Flaky tests and
  overlaps would both make large batches less useful.
- Pull requests arrive at random (Poisson), 0.5 or 2 per test run: a quiet
  queue and a busy one.
- 10 seeds of 2000 pull requests each.

"Falls behind" means more than 100 pull requests were still waiting when the
last one arrived, so its waits would only grow with a longer run.

**Best** is, of the settings that keep up and have a 90th-percentile (p90) wait
within 10% of the lowest, the one with the fewest runs. **Fewest runs** ignores
the wait, among the settings that keep up.

## What it says

- **One run at a time, as today:** a larger batch never costs more than testing
  one by one, up to 15% broken. In a quiet queue, batches of 2, 4 and 8 are
  nearly the same, as batches rarely fill. In a busy one, batches of 4 or 8 keep up
  up to 3% broken, and from 5% no batch size keeps up with one run at a time.
- **Several runs at once** buy shorter waits with more test runs, many of them
  cancelled. In a busy queue with 10% or more broken, batches of 4 and 8 fall
  behind at every number of runs, and with 8 at once they cost more runs than
  batches of 1 or 2.

## Landing a batch with the ones it was built on

The train above lands in order: when a batch fails, the runs on top of it are
cancelled. Another rule, **skip-ahead**, lets them finish: when one passes, it
lands together with every batch it was built on, as that exact commit.

```bash
python3 bench/queue-sizes/sim.py --skip-ahead --write   # the tables below and skip-ahead.csv (about 3 minutes on 4 cores)
```

What this comparison adds to the assumptions above:

- Each run, main's included, fails by chance 0, 2 or 5 times in 100, on its own.
- One broken pull request in five is repaired by one of the next three that are
  not broken: alone it fails, with the repair it passes. **This share is made
  up, and the red commits below scale with it.** With no repairs there are
  none, under either rule. It is also generous: the queue does not test pull
  requests that touch the same code on top of each other, so only a repair in
  other files can pass this way.
- Under skip-ahead a failed batch waits for the runs already on top of it, and
  is split, or its pull request sent back, only when none of them passed. No new
  run is started on top of a failed batch.
- If main fails every try, nobody is blamed and the pull request is tried again.
- 30 seeds of 2000 pull requests, batches of up to 1 and 4, 2, 4 and 8 runs at
  once. The tables show batches of 4; `skip-ahead.csv` has every setting, plus
  `in-order-retries-2`, the in-order rule with `--retries 2`.

"Sent back wrongly" is a pull request that is not broken. A broken one that a
later one repairs is not counted there: it is in `broken_sent_back` or
`broken_landed` in the CSV. A "red commit" is a commit on main, one per landed
pull request, whose tests would fail if it were checked out alone. In order has
some too: a pull request and its repair in one batch.

What it shows, for batches of 4:

- **Runs barely change**: from 0.09 fewer to 0.12 more per landed pull request.
- **Flaky runs send fewer good pull requests back.** With 5% flaky runs, 4 at
  once and 5% broken, 2.15 → 0.67 per 1000 in the quiet queue and 1.40 → 0.12
  in the busy one.
- **The slowest waits mostly get longer**, because a failed batch now waits
  for later runs before it is split: p95 2.0 → 3.0 in the quiet queue at 5%
  broken. They get shorter in some busy cases with 10% broken, and a little
  with flaky runs at 1% broken.
- **More red commits**: with 5% broken and 4 at once, 0.3 → 5 per 1000 landed in
  the quiet queue and 3 → 15 in the busy one; with 10% broken, 1 → 11 and
  11 → 31.
- **`--retries 2` removes more wrong send-backs without that price**: 2.15 →
  0.10 per 1000 in the quiet case above. It costs more runs (1.26 → 1.35), and
  in a busy queue with many broken pull requests much longer waits.

<!-- skip-ahead: written by sim.py --skip-ahead --write -->

### 0.5 pull requests arriving per test run, batches of 4

| Broken | Flaky | At once | Runs per landed PR | Median wait | p95 wait | Sent back wrongly, per 1000 PRs | Red commits, per 1000 landed |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1% | 0% | 2 | 1.02 → 1.02 | 1.0 → 1.0 | 1.3 → 1.4 | 0.00 → 0.00 | 0.03 → 0.35 |
| 1% | 0% | 4 | 1.03 → 1.03 | 1.0 → 1.0 | 1.0 → 1.0 | 0.00 → 0.00 | 0.00 → 0.61 |
| 1% | 0% | 8 | 1.03 → 1.04 | 1.0 → 1.0 | 1.0 → 1.0 | 0.00 → 0.00 | 0.00 → 0.61 |
| 1% | 2% | 2 | 1.04 → 1.04 | 1.0 → 1.0 | 1.6 → 1.5 | 0.35 → 0.08 | 0.03 → 0.35 |
| 1% | 2% | 4 | 1.05 → 1.05 | 1.0 → 1.0 | 1.0 → 1.0 | 0.32 → 0.07 | 0.00 → 0.61 |
| 1% | 2% | 8 | 1.05 → 1.05 | 1.0 → 1.0 | 1.0 → 1.0 | 0.35 → 0.05 | 0.00 → 0.61 |
| 1% | 5% | 2 | 1.07 → 1.07 | 1.0 → 1.0 | 2.0 → 1.9 | 2.33 → 0.87 | 0.03 → 0.35 |
| 1% | 5% | 4 | 1.09 → 1.09 | 1.0 → 1.0 | 2.0 → 1.6 | 2.57 → 1.02 | 0.00 → 0.61 |
| 1% | 5% | 8 | 1.09 → 1.09 | 1.0 → 1.0 | 2.0 → 1.6 | 2.57 → 1.00 | 0.00 → 0.61 |
| 5% | 0% | 2 | 1.16 → 1.16 | 1.0 → 1.0 | 2.1 → 3.0 | 0.00 → 0.00 | 0.33 → 2.53 |
| 5% | 0% | 4 | 1.20 → 1.20 | 1.0 → 1.0 | 2.0 → 3.0 | 0.00 → 0.00 | 0.25 → 5.13 |
| 5% | 0% | 8 | 1.20 → 1.21 | 1.0 → 1.0 | 2.0 → 3.1 | 0.00 → 0.00 | 0.25 → 5.13 |
| 5% | 2% | 2 | 1.18 → 1.18 | 1.0 → 1.0 | 2.2 → 3.0 | 0.30 → 0.12 | 0.35 → 2.52 |
| 5% | 2% | 4 | 1.22 → 1.22 | 1.0 → 1.0 | 2.0 → 3.1 | 0.30 → 0.13 | 0.26 → 5.13 |
| 5% | 2% | 8 | 1.22 → 1.23 | 1.0 → 1.0 | 2.0 → 3.2 | 0.28 → 0.15 | 0.25 → 5.13 |
| 5% | 5% | 2 | 1.22 → 1.21 | 1.0 → 1.0 | 2.4 → 3.0 | 2.17 → 0.73 | 0.35 → 2.59 |
| 5% | 5% | 4 | 1.26 → 1.25 | 1.0 → 1.0 | 2.2 → 3.2 | 2.15 → 0.67 | 0.26 → 5.13 |
| 5% | 5% | 8 | 1.26 → 1.26 | 1.0 → 1.0 | 2.2 → 3.3 | 2.08 → 0.73 | 0.26 → 5.13 |
| 10% | 0% | 2 | 1.38 → 1.38 | 1.0 → 1.0 | 3.4 → 4.0 | 0.00 → 0.00 | 1.13 → 6.40 |
| 10% | 0% | 4 | 1.45 → 1.47 | 1.0 → 1.0 | 3.3 → 4.5 | 0.00 → 0.00 | 0.96 → 10.97 |
| 10% | 0% | 8 | 1.45 → 1.48 | 1.0 → 1.0 | 3.3 → 4.7 | 0.00 → 0.00 | 0.96 → 11.01 |
| 10% | 2% | 2 | 1.40 → 1.40 | 1.0 → 1.0 | 3.5 → 4.0 | 0.20 → 0.13 | 1.13 → 6.40 |
| 10% | 2% | 4 | 1.47 → 1.49 | 1.0 → 1.0 | 3.4 → 4.7 | 0.30 → 0.15 | 0.94 → 11.03 |
| 10% | 2% | 8 | 1.48 → 1.50 | 1.0 → 1.0 | 3.4 → 4.8 | 0.32 → 0.17 | 0.94 → 11.03 |
| 10% | 5% | 2 | 1.43 → 1.43 | 1.0 → 1.0 | 3.6 → 4.2 | 1.95 → 0.90 | 1.17 → 6.82 |
| 10% | 5% | 4 | 1.51 → 1.52 | 1.0 → 1.0 | 3.5 → 4.9 | 1.87 → 0.90 | 0.98 → 11.03 |
| 10% | 5% | 8 | 1.52 → 1.53 | 1.0 → 1.0 | 3.5 → 5.0 | 1.88 → 1.07 | 0.98 → 11.07 |

### 2 pull requests arriving per test run, batches of 4

| Broken | Flaky | At once | Runs per landed PR | Median wait | p95 wait | Sent back wrongly, per 1000 PRs | Red commits, per 1000 landed |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1% | 0% | 2 | 0.77 → 0.77 | 1.1 → 1.1 | 2.6 → 3.2 | 0.00 → 0.00 | 0.32 → 1.36 |
| 1% | 0% | 4 | 0.99 → 0.98 | 1.0 → 1.0 | 1.6 → 2.3 | 0.00 → 0.00 | 0.08 → 3.06 |
| 1% | 0% | 8 | 1.05 → 1.04 | 1.0 → 1.0 | 1.4 → 2.5 | 0.00 → 0.00 | 0.05 → 3.06 |
| 1% | 2% | 2 | 0.78 → 0.77 | 1.2 → 1.1 | 3.0 → 3.3 | 0.25 → 0.00 | 0.29 → 1.39 |
| 1% | 2% | 4 | 1.00 → 1.00 | 1.0 → 1.0 | 2.0 → 2.3 | 0.35 → 0.00 | 0.08 → 3.01 |
| 1% | 2% | 8 | 1.07 → 1.06 | 1.0 → 1.0 | 2.0 → 2.6 | 0.37 → 0.02 | 0.10 → 3.01 |
| 1% | 5% | 2 | 0.79 → 0.78 | 1.2 → 1.2 | 3.4 → 3.4 | 1.05 → 0.02 | 0.47 → 1.50 |
| 1% | 5% | 4 | 1.03 → 1.02 | 1.0 → 1.0 | 2.4 → 2.4 | 1.88 → 0.07 | 0.13 → 3.01 |
| 1% | 5% | 8 | 1.10 → 1.09 | 1.0 → 1.0 | 2.2 → 2.7 | 2.35 → 0.17 | 0.05 → 3.06 |
| 5% | 0% | 2 | 0.86 → 0.84 | 1.5 → 1.6 | 9.8 → 10.3 | 0.00 → 0.00 | 3.79 → 11.08 |
| 5% | 0% | 4 | 1.16 → 1.13 | 1.0 → 1.0 | 6.9 → 9.3 | 0.00 → 0.00 | 2.55 → 15.49 |
| 5% | 0% | 8 | 1.32 → 1.37 | 1.0 → 1.0 | 6.5 → 13.0 | 0.00 → 0.00 | 2.13 → 15.58 |
| 5% | 2% | 2 | 0.87 → 0.85 | 1.7 → 1.7 | 10.6 → 10.6 | 0.10 → 0.00 | 4.05 → 11.11 |
| 5% | 2% | 4 | 1.18 → 1.14 | 1.0 → 1.0 | 7.1 → 9.5 | 0.20 → 0.00 | 2.73 → 15.39 |
| 5% | 2% | 8 | 1.35 → 1.39 | 1.0 → 1.0 | 6.7 → 13.2 | 0.18 → 0.02 | 2.19 → 15.58 |
| 5% | 5% | 2 | 0.88 → 0.86 | 2.0 → 1.8 | 11.5 → 11.3 | 0.75 → 0.08 | 4.19 → 10.96 |
| 5% | 5% | 4 | 1.21 → 1.16 | 1.1 → 1.1 | 7.9 → 9.8 | 1.40 → 0.12 | 2.59 → 15.47 |
| 5% | 5% | 8 | 1.40 → 1.42 | 1.0 → 1.0 | 7.2 → 13.5 | 1.38 → 0.12 | 2.05 → 15.61 |
| 10% | 0% | 2 | 1.07 → 1.04 | behind → behind | behind → behind | 0.00 → 0.00 | 13.12 → 25.18 |
| 10% | 0% | 4 | 1.53 → 1.47 | 9.3 → 9.5 | 44.2 → 32.0 | 0.00 → 0.00 | 11.12 → 31.19 |
| 10% | 0% | 8 | 2.21 → 2.32 | 6.4 → 13.7 | 30.5 → 32.8 | 0.00 → 0.00 | 10.19 → 31.19 |
| 10% | 2% | 2 | 1.09 → 1.05 | behind → behind | behind → behind | 0.03 → 0.03 | 12.96 → 25.71 |
| 10% | 2% | 4 | 1.56 → 1.48 | behind → 9.8 | behind → 33.2 | 0.03 → 0.00 | 11.05 → 31.24 |
| 10% | 2% | 8 | 2.27 → 2.35 | 7.4 → 14.0 | 36.8 → 33.8 | 0.05 → 0.00 | 10.30 → 31.48 |
| 10% | 5% | 2 | 1.11 → 1.07 | behind → behind | behind → behind | 0.18 → 0.08 | 13.20 → 25.60 |
| 10% | 5% | 4 | 1.59 → 1.49 | behind → 10.6 | behind → 36.2 | 0.45 → 0.22 | 11.29 → 31.63 |
| 10% | 5% | 8 | 2.38 → 2.37 | 9.5 → 14.7 | 42.5 → 35.4 | 0.50 → 0.08 | 9.92 → 31.34 |

<!-- skip-ahead: end -->

<!-- results: written by sim.py --write -->

## Best setting

| Arrivals per run | Broken | Best | Fewest runs |
| --- | --- | --- | --- |
| 0.5 | 1% | batch 8, 2 at once: 1.01 runs, p90 1.0 | batch 8, 1 at once: 0.92 runs, p90 1.8 |
| 0.5 | 3% | batch 8, 4 at once: 1.11 runs, p90 1.0 | batch 4, 1 at once: 0.98 runs, p90 1.9 |
| 0.5 | 5% | batch 8, 4 at once: 1.20 runs, p90 1.0 | batch 4, 1 at once: 1.03 runs, p90 1.9 |
| 0.5 | 10% | batch 8, 4 at once: 1.45 runs, p90 2.1 | batch 4, 1 at once: 1.20 runs, p90 3.1 |
| 0.5 | 15% | batch 2, 4 at once: 1.77 runs, p90 3.0 | batch 4, 1 at once: 1.39 runs, p90 5.1 |
| 2 | 1% | batch 8, 8 at once: 1.04 runs, p90 1.0 | batch 8, 1 at once: 0.48 runs, p90 3.0 |
| 2 | 3% | batch 2, 8 at once: 1.20 runs, p90 2.7 | batch 8, 1 at once: 0.50 runs, p90 13.3 |
| 2 | 5% | batch 1, 8 at once: 1.50 runs, p90 3.5 | batch 8, 2 at once: 0.86 runs, p90 9.3 |
| 2 | 10% | batch 1, 8 at once: 2.25 runs, p90 7.0 | batch 2, 4 at once: 1.51 runs, p90 30.5 |
| 2 | 15% | batch 1, 8 at once: 3.34 runs, p90 33.4 | batch 1, 8 at once: 3.34 runs, p90 33.4 |

## 0.5 pull requests arriving per test run

Each cell: runs per landed pull request / median wait / p90 wait.

### 1% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.03 / 1.0 / 2.6 | 1.03 / 1.0 / 1.1 | 1.04 / 1.0 / 1.0 | 1.04 / 1.0 / 1.0 |
| 2 | 0.93 / 1.0 / 1.8 | 1.02 / 1.0 / 1.0 | 1.03 / 1.0 / 1.0 | 1.03 / 1.0 / 1.0 |
| 4 | 0.92 / 1.0 / 1.8 | 1.01 / 1.0 / 1.0 | 1.03 / 1.0 / 1.0 | 1.03 / 1.0 / 1.0 |
| 8 | 0.92 / 1.0 / 1.8 | 1.01 / 1.0 / 1.0 | 1.03 / 1.0 / 1.0 | 1.03 / 1.0 / 1.0 |

### 3% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.09 / 1.1 / 2.9 | 1.12 / 1.0 / 1.3 | 1.13 / 1.0 / 1.0 | 1.13 / 1.0 / 1.0 |
| 2 | 0.99 / 1.0 / 1.9 | 1.09 / 1.0 / 1.2 | 1.12 / 1.0 / 1.0 | 1.12 / 1.0 / 1.0 |
| 4 | 0.98 / 1.0 / 1.9 | 1.09 / 1.0 / 1.2 | 1.11 / 1.0 / 1.0 | 1.11 / 1.0 / 1.0 |
| 8 | 0.98 / 1.0 / 1.9 | 1.09 / 1.0 / 1.2 | 1.11 / 1.0 / 1.0 | 1.11 / 1.0 / 1.0 |

### 5% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.15 / 1.2 / 3.2 | 1.20 / 1.0 / 1.5 | 1.22 / 1.0 / 1.0 | 1.23 / 1.0 / 1.0 |
| 2 | 1.05 / 1.0 / 2.0 | 1.17 / 1.0 / 1.3 | 1.21 / 1.0 / 1.0 | 1.21 / 1.0 / 1.0 |
| 4 | 1.03 / 1.0 / 1.9 | 1.16 / 1.0 / 1.3 | 1.20 / 1.0 / 1.0 | 1.20 / 1.0 / 1.0 |
| 8 | 1.03 / 1.0 / 1.9 | 1.16 / 1.0 / 1.3 | 1.20 / 1.0 / 1.0 | 1.20 / 1.0 / 1.0 |

### 10% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.31 / 1.4 / 4.0 | 1.43 / 1.0 / 2.4 | 1.49 / 1.0 / 2.0 | 1.50 / 1.0 / 1.9 |
| 2 | 1.21 / 1.1 / 3.2 | 1.39 / 1.0 / 2.2 | 1.46 / 1.0 / 2.0 | 1.46 / 1.0 / 2.0 |
| 4 | 1.20 / 1.1 / 3.1 | 1.38 / 1.0 / 2.2 | 1.45 / 1.0 / 2.1 | 1.46 / 1.0 / 2.1 |
| 8 | 1.20 / 1.1 / 3.1 | 1.38 / 1.0 / 2.2 | 1.45 / 1.0 / 2.1 | 1.45 / 1.0 / 2.1 |

### 15% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.49 / 1.6 / 4.9 | 1.68 / 1.0 / 3.1 | 1.79 / 1.0 / 2.8 | 1.81 / 1.0 / 2.8 |
| 2 | 1.39 / 1.3 / 4.5 | 1.65 / 1.0 / 3.1 | 1.77 / 1.0 / 3.0 | 1.78 / 1.0 / 3.0 |
| 4 | 1.39 / 1.3 / 5.1 | 1.64 / 1.0 / 3.3 | 1.76 / 1.0 / 3.2 | 1.77 / 1.0 / 3.2 |
| 8 | 1.39 / 1.3 / 5.2 | 1.64 / 1.0 / 3.3 | 1.76 / 1.0 / 3.2 | 1.77 / 1.0 / 3.2 |

## 2 pull requests arriving per test run

Each cell: runs per landed pull request / median wait / p90 wait.

### 1% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.03 / falls behind | 1.04 / falls behind | 1.06 / 1.0 / 1.5 | 1.08 / 1.0 / 1.0 |
| 2 | 0.54 / falls behind | 0.80 / 1.2 / 2.0 | 1.00 / 1.0 / 1.2 | 1.05 / 1.0 / 1.0 |
| 4 | 0.48 / 1.6 / 4.4 | 0.77 / 1.1 / 1.7 | 0.99 / 1.0 / 1.2 | 1.05 / 1.0 / 1.0 |
| 8 | 0.48 / 1.5 / 3.0 | 0.77 / 1.1 / 1.7 | 0.99 / 1.0 / 1.2 | 1.04 / 1.0 / 1.0 |

### 3% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.09 / falls behind | 1.13 / falls behind | 1.21 / 1.0 / 3.4 | 1.27 / 1.0 / 2.5 |
| 2 | 0.63 / falls behind | 0.86 / 1.4 / 5.3 | 1.10 / 1.0 / 3.0 | 1.20 / 1.0 / 2.7 |
| 4 | 0.50 / 4.0 / 16.0 | 0.82 / 1.2 / 4.6 | 1.08 / 1.0 / 3.1 | 1.18 / 1.0 / 3.0 |
| 8 | 0.50 / 1.9 / 13.3 | 0.81 / 1.2 / 4.8 | 1.07 / 1.0 / 3.4 | 1.17 / 1.0 / 3.2 |

### 5% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.15 / falls behind | 1.22 / falls behind | 1.37 / 1.2 / 4.7 | 1.50 / 1.0 / 3.5 |
| 2 | 0.72 / falls behind | 0.91 / 2.8 / 9.5 | 1.20 / 1.0 / 4.7 | 1.37 / 1.0 / 3.8 |
| 4 | 0.55 / falls behind | 0.87 / 1.6 / 8.1 | 1.18 / 1.0 / 5.7 | 1.36 / 1.0 / 5.0 |
| 8 | 0.53 / falls behind | 0.86 / 1.5 / 9.3 | 1.18 / 1.0 / 7.0 | 1.36 / 1.0 / 6.7 |

### 10% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.31 / falls behind | 1.48 / falls behind | 1.81 / 8.3 / 27.5 | 2.25 / 2.3 / 7.0 |
| 2 | 0.96 / falls behind | 1.18 / falls behind | 1.51 / 8.0 / 30.5 | 2.02 / 3.5 / 13.5 |
| 4 | 0.87 / falls behind | 1.14 / falls behind | 1.61 / falls behind | 2.45 / falls behind |
| 8 | 0.89 / falls behind | 1.20 / falls behind | 1.81 / falls behind | 3.08 / falls behind |

### 15% broken

| Batch | 1 at once | 2 at once | 4 at once | 8 at once |
| --- | --- | --- | --- | --- |
| 1 | 1.49 / falls behind | 1.76 / falls behind | 2.30 / falls behind | 3.34 / 10.9 / 33.4 |
| 2 | 1.22 / falls behind | 1.56 / falls behind | 2.03 / falls behind | 3.17 / falls behind |
| 4 | 1.21 / falls behind | 1.62 / falls behind | 2.37 / falls behind | 4.11 / falls behind |
| 8 | 1.27 / falls behind | 1.76 / falls behind | 2.72 / falls behind | 4.91 / falls behind |
