# Find out which CI runs are worth their price

A CI bill grows with the number of pull requests, and coding agents open many.
But not every workflow finds something. `yonk ci savings` reads your GitHub
Actions history and shows, for each workflow, what it cost and how often it
failed on a commit where nothing else did:

```bash
yonk ci savings
```

It needs the [`gh`](https://cli.github.com) command line tool, signed in, and
changes nothing. This is Yonk's own repository over 10 days in December 2026
(shortened):

```text
70485 billed minutes in 10 days, $427 at GitHub's list price ($1248 a month)

workflow                       runs  minutes  share  failures  alone  advice
ci.yml                         1493    29362    42%        88     83  keep
python.yml                     1285     7967    11%         0      0  every 6 h: saves 7762 min
runner-image.yml                937     7621    11%         2      0  every 6 h: saves 7353 min
perf.yml                        731     4191     6%         1      0  every 6 h: saves 4008 min
yonk-check.yml                  827     3914     6%         2      0  keep (does more than check)

Running 8 of them every 6 hours instead of on every push saves 32154 minutes (46%), $564 a month.
Of the failures in these 10 days, 1 would have been found up to 6 hours later; the rest also failed a workflow that stays.
```

## How it decides

`alone` counts the commits where this workflow failed and no workflow that keeps
running on every push did. The advice is to run a workflow less when that
happened in at most 1 of 100 runs. A workflow stays as it is when

- it caught more than that by itself;
- it has fewer than 30 finished runs, or isn't started by pushes and pull
  requests;
- it does more than check: it can write, uses a secret, or names a deployment
  environment. The same goes for one whose file isn't in your checkout.

When two workflows catch the same failures, one of them stays.

A failure doesn't count when another run of the workflow passed on the same
commit. That is a flaky test, not a find.

## What to do with it

Replace the `push` and `pull_request` triggers of those workflows with a
schedule, as the command prints. Then their cost stays the same however many
pull requests you merge.

You give up one thing: a failure only they catch shows up hours later, on a main
that has moved on, and somebody has to find the change that caused it. The
command says how many of those your history had. `--every 2` makes the wait
shorter, and the saving smaller.

If a workflow is a required check, remove it from the branch rules first. Pull
requests would wait for it forever.

## How exact the numbers are

- Every run in the period is counted (`--days`, 14 by default). Minutes come from
  the jobs of 15 runs of each workflow (`--sample`), each rounded up to a whole
  minute, as GitHub bills them.
- Prices are GitHub's list prices of December 2026 for its standard runners.
  Larger machines count as standard ones, so your bill can be higher. Self-hosted
  machines count as free, and so do public repositories on your real bill.
- The past is no promise. A workflow that caught nothing in two weeks can catch
  something in the third.

`--json` prints it all for a script. `--save FILE` keeps the history, and
`--from FILE` reads it again without asking GitHub, for example with another
`--every`.
