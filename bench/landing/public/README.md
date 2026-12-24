# How ten public repos land pull requests

How often main is red, for how long, and how long a pull request waits to
merge, in ten busy public repos over the same 14 days. It gives a repo's own
numbers from [`measure.py`](../measure.py) something to stand next to. The
repos are in a fixed order, not a ranking.

```bash
GH_TOKEN=... python3 -I bench/landing/public/collect.py   # read GitHub, save data/ (slow)
python3 -I bench/landing/public/report.py                 # rewrite the tables below, offline
python3 -I bench/landing/public/report.py --check         # exit 1 if they are out of date
python3 -m unittest discover -s bench/landing/public      # tests, offline
```

`collect.py` skips a repo that is already saved, so run it again after a
failure. To put your own repo next to these, run `measure.py` on it for 14 days
and name your main test workflow with `--workflow`.

<!-- tables:start (report.py writes this part) -->

**Not measured yet.** No history has been saved: the environment this was
written in could not read other repos through GitHub's API. Run `collect.py`,
then `report.py`, which replaces this note with the tables. Two tests fail
until then, on purpose.

<!-- tables:end -->

## How the repos were picked

The list, dates and workflows in [`repos.toml`](repos.toml) were committed
before any run history was read, and no repo is swapped after its numbers are
seen. Each repo had to:

- be mainly TypeScript, Python or Go, and well known;
- show about 50 or more merged pull requests in the commit titles of
  10 to 23 December 2026;
- run its main test workflow on every push to its default branch, with no path
  filter, so that a red main can be seen.

Some have a `merge_group` trigger in that workflow and some don't. The trigger
only shows that a queue is possible; queue runs in the saved data show use.

Looked at and left out: biome, workers-sdk, prisma and gitea don't run their
main tests on pushes to main. Zulip's commit titles carry no pull request
numbers. home-assistant and mlflow are very large to read.

## What the numbers can't show

The definitions and limits in [the parent README](../README.md) apply. The ones
that matter most here:

- **Required is our choice** of one workflow, not the repo's own setting. A
  failure in any other workflow or CI service is invisible, so main can be worse
  than shown.
- **A failure is not always a bad change.** Flaky tests and outside services
  count as red too, and an unexplained failure counts as failing tests.
- **A cancelled run says nothing about main.** A repo that cancels old runs has
  many commits without a result and may hide red ones.
- **The wait includes people.** It runs from ready to merged, so it is mostly
  review time in many repos, not CI or queue time.
- **A queue changes what main shows.** It can land several pull requests in one
  push, and a failure inside the queue never reaches main.
- **Time to green depends on how often main gets a push**, because a later green
  commit ends the red period.
- **Two weeks in December is a small sample**, close to holidays. Our own
  baseline covers 9 days and one very different way of working.
- Under 20 merged pull requests a repo is marked `too few to compare`.

The repos differ in size, tests and review rules, so a difference between two
rows does not say which one works better, or why.
