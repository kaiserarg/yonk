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
67002 billed minutes in 10 days, $406 at GitHub's list price ($1217 a month)

workflow                       runs  minutes  share  failures  alone  advice
ci.yml                         1506    29329    44%        89     84  keep (may do more than check)
python.yml                     1289     6348     9%         2      0  every 6 h: saves 6110 min
runner-image.yml                940     5687     8%         2      0  every 6 h: saves 5280 min
perf.yml                        734     4991     7%         0      0  keep (reads its pull request)
yonk-check.yml                  833     4165     6%         2      0  keep (may do more than check)

Running 7 of them every 6 hours instead of on every push saves 23650 minutes (35%), $426 a month.
Of the failures in these 10 days, 1 would have been found up to 6 hours later; for the rest, a workflow that stays failed on the same commit.
```

## How it decides

`alone` counts the commits where this workflow failed and no workflow that keeps
running on every push did. The advice is to run a workflow less when that
happened on at most 1 of 100 commits. A workflow stays as it is when

- it caught more than that by itself;
- it finished on fewer than 100 commits, or isn't started by pushes and pull
  requests;
- the schedule would cost almost as much as it costs now, or GitHub bills
  nothing for it;
- it reads the push or pull request that started it, which a scheduled run
  doesn't have, or starts when a title or label changes;
- its file is gone from the default branch, or it is turned off;
- it may do more than check: its file on the default branch grants a `write`
  permission, uses a secret, names a deployment environment, uploads an
  artifact, calls another workflow file, has no
  `permissions` block for the whole file, or another workflow starts when it
  finishes.

When two workflows catch the same failures, one of them stays. A workflow that
was red anyway covers for no other: around the time of the failure, at least half
of its runs must have passed. Two that failed on the same commit may still have found
different things: the history can't tell. `failures` counts runs, `alone` commits.

A failure doesn't count when another run of the workflow passed on the same
commit for the same kind of event. That is a flaky test, not a find.

## What to do with it

First look at what each of those workflows checks. The command reads words in the
file, not what the actions in it do. A check that compares a pull request with its
base, such as a changelog or commit message check, finds nothing on a schedule:
leave it as it is.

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

- Every run in the period that passed, failed or was cancelled is counted
  (`--days`, 14 by default). Minutes come from
  the jobs of 40 runs of each workflow (`--sample`), each rounded up to a whole
  minute, as GitHub bills them. A scheduled run is priced as one that wasn't
  cancelled. Another sample gives slightly different minutes.
- Prices are GitHub's list prices of December 2026 for its standard runners.
  Larger machines count as standard ones, so your bill can be higher. Jobs on
  self-hosted machines, or on those of another company, are left out. Public repositories pay nothing for standard
  runners.
- The past is no promise. A workflow that caught nothing in two weeks can catch
  something in the third.

`--json` prints it all for a script. `--save FILE` keeps the history, and
`--from FILE` reads it again without asking GitHub, for example with another
`--every`.
