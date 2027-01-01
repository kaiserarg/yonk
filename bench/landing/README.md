# How pull requests land

`measure.py` reads a repo's own GitHub history and prints how often main was
red, how much CI a merged change costs, and how long a pull request waits to
merge. Run it on a period before and a period after a change such as a merge
queue. Python 3.11+ standard library only; every call is a GET.

```bash
# read a period, save it, report it (dates are UTC; --until is not included)
python3 bench/landing/measure.py --repo owner/name --since 2026-12-15 --until 2026-12-24 \
  --out before.json
# the report on a saved period again, offline
python3 bench/landing/measure.py --from bench/landing/baseline-yonk.json
# two saved periods side by side
python3 bench/landing/measure.py --compare before.json after.json
# tests
python3 -m unittest discover -s bench/landing -v
```

Set `GH_TOKEN` or `GITHUB_TOKEN` to a token that can read the repo. Name the
workflows that must pass with `--workflow lint.yml`, repeated for more; the
default is `ci.yml`. A fetch makes a request or more for each timed run and
each merged PR, so `--job-sample 200` is much quicker than the default 1000.

## Baseline: kaiserarg/yonk, before it was made anew

These numbers are from an earlier repository of the same name. This one was made
on December 29, 2026, without the old pull requests, runs and commits, so GitHub
can't show them here. `baseline-yonk.json` keeps what the report needs. Changes
here now land straight on main, without pull requests, so there is no period after
it to compare with.

```text
9.0 days, 260 merged PRs
kaiserarg/yonk, 2026-12-15T00:00:00Z to 2026-12-24T00:00:00Z, read 2026-12-24T00:49:10Z
required workflows: .github/workflows/ci.yml

days                                      9.0
merged PRs                                260
merged PRs per day                        28.9
ready to merged, median                   36m 34s
ready to merged, 90th percentile          1h 21m
main commits, required run ended          266
main red, failing tests: commits          1 (0.4%)
  time to green, median                   9h 02m
  time to green, longest                  9h 02m
  never green again                       0
main without a result, runner: commits    133 (50.0%)
  machine failed                          0
  cancelled, replaced by a newer push     133
  cancelled, other                        0
  time to green, median                   3h 52m
  time to green, longest                  10h 02m
  never green again                       0
CI runs per merged PR, all CI             24.2
CI minutes per merged PR, all CI          130.0
  runs, and how many were timed           6294, 1000
CI runs per merged PR, its own            10.8
CI minutes per merged PR, its own         61.3
  runs, and how many were timed           2800, 444
  PRs opened and merged in the period     260
reruns after a failure                    0
  passed on the same commit (flaky)       n/a
```

- The one commit red from failing tests is `ebdcb06a0b` of the old repository. A newer push cancelled
  its run, but the `rust` job had already failed.
- Half of main's commits never got a full result, because the next push
  cancelled their run. This is what a queue should change first.
- No run was rerun, so this period says nothing about flaky tests.

## What the numbers mean

- **Required** is our choice (`--workflow`), not GitHub's setting. Only push
  runs on the default branch count.
- **Red, failing tests**: a required run failed on that commit, even if a rerun
  then passed. A failure with no explanation, or a timeout, counts here.
- **Without a result, runner**: every failed job ran out of disk, lost its
  runner or never got one, or the run was cancelled before any job failed.
  "Replaced" means a newer push had started the same workflow by then.
- **Time to green**: from the end of the failed attempt until that commit or a
  later one had passed every required workflow. It is 0 if a later commit was
  already green. A commit with no green after it is listed as still red and
  left out of the median.
- **All CI** is every run in the period except scheduled ones, divided by the
  merged PRs, so it includes main and abandoned work. Use it for before and
  after. **Its own** is the runs on the PR's branch while it was open, plus its
  merge queue runs, for PRs opened and merged in the period.
- **Ready to merged** starts when the PR last left draft, or when it was opened.
  The 90th percentile is the nearest rank.
- **Flaky**: of the reruns that followed a failure, the share that passed.
- `n/a` means there was nothing to divide by.

## Limits

- Under 20 merged PRs the report says `too few to compare`.
- Minutes are job run time from an even sample of runs, scaled up. They are not
  billed minutes, which round up and weigh macOS and Windows more.
- Skipped runs count as runs, at no minutes.
- Tests that `yonk queue` runs on a local machine are invisible to GitHub.
- A cancelled run says nothing about whether main was good.
- A rerun that passes suggests a flaky test; it doesn't prove one.
- A required workflow that skips some commits (path filters) can't turn those
  commits green, so time to green reads too long. Don't name one.
- A broken workflow file shows up as a startup failure, counted under runner.
- GitHub doesn't keep runs for ever, so save a period soon after it ends.
