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
ci.yml                         1506    29329    44%        89     84  keep
python.yml                     1289     6348     9%         2      0  every 6 h: saves 6151 min
runner-image.yml                940     5687     8%         2      0  every 6 h: saves 5445 min
perf.yml                        734     4991     7%         0      0  every 6 h: saves 4719 min
yonk-check.yml                  833     4165     6%         2      0  keep (may do more than check)

Running 8 of them every 6 hours instead of on every push saves 28822 minutes (43%), $519 a month.
Of the failures in these 10 days, 1 would have been found up to 6 hours later; the rest also failed a workflow that stays.
```

## How it decides

`alone` counts the commits where this workflow failed and no workflow that keeps
running on every push did. The advice is to run a workflow less when that
happened in at most 1 of 100 runs. A workflow stays as it is when

- it caught more than that by itself;
- it has fewer than 30 finished runs, or isn't started by pushes and pull
  requests;
- the schedule would run it almost as often as it runs now;
- it may do more than check: its file on the default branch grants a `write`
  permission, uses a secret, names a deployment environment, or has no
  `permissions` block for the whole file.

When two workflows catch the same failures, one of them stays.

A failure doesn't count when another run of the workflow passed on the same
commit for the same kind of event. That is a flaky test, not a find.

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
  the jobs of 40 runs of each workflow (`--sample`), each rounded up to a whole
  minute, as GitHub bills them. Another sample gives slightly different minutes.
- Prices are GitHub's list prices of December 2026 for its standard runners.
  Larger machines count as standard ones, so your bill can be higher. Jobs on
  self-hosted machines are left out. Public repositories pay nothing for standard
  runners.
- The past is no promise. A workflow that caught nothing in two weeks can catch
  something in the third.

`--json` prints it all for a script. `--save FILE` keeps the history, and
`--from FILE` reads it again without asking GitHub, for example with another
`--every`.
