# Set up the Yonk merge queue

Two pull requests can each pass their tests and still break main together. The
merge queue prevents that: it merges queued pull requests onto the current main
with Yonk, tests that exact merge, and moves main to it only if the tests pass.
Pull requests that change different functions are tested and landed as one
batch.

There is no server. The queue is a Git ref in your repository
(`refs/yonk/queue`), and a GitHub Actions workflow runs it: add the label
`queue` to a pull request, and it lands or comes back with the reason.

## See it first, without GitHub

[`merge-queue.sh`](merge-queue.sh) runs the queue against a local bare
repository in a temp directory. You need `yonk` and Git 2.38 or later:

```bash
npm i -g yonk-cli      # or: cargo install yonk --version 0.0.1-beta.1
bash docs/guides/merge-queue.sh            # or pass a directory: ... /tmp/demo
```

Three pull requests are queued, and the third fails the tests. The queue splits
the failing batch until it knows which one is to blame:

```text
== 3. Run the queue: #1 and #2 land, #3 is sent back
batch failed (tests failed (exit status: 1)); bisecting [1] | [2, 3]
landed #1 as 75ab6d1522
batch failed (tests failed (exit status: 1)); bisecting [2] | [3]
landed #2 as da2bf2b35b
ejected #3: tests failed (exit status: 1)
queue empty
```

The script then shows a retry, a broken main and a pull request that leaves the
queue.

## Set it up

**1. Create the label.**

```bash
gh label create queue --description "Land this with the merge queue"
```

**2. Add the workflow** as `.github/workflows/yonk-queue.yml` on your default
branch, and put your own setup and tests in `test-command`:

```yaml
name: Yonk queue
on:
  pull_request_target:
    types: [labeled, unlabeled, closed, synchronize, edited]
  push:
    branches: [main]
  workflow_dispatch:
permissions:
  contents: write              # push to main and refs/yonk/queue
  pull-requests: write         # comment on PRs and remove the label
jobs:
  entry:                       # label added: enqueue; removed, PR closed, new commits or new base: dequeue
    if: github.event.action == 'closed' || github.event.label.name == 'queue' || ((github.event.action == 'synchronize' || (github.event.action == 'edited' && github.event.changes.base)) && contains(github.event.pull_request.labels.*.name, 'queue'))
    runs-on: ubuntu-latest
    concurrency: yonk-queue-pr-${{ github.event.pull_request.number }}
    steps:
      - name: Refuse a pull request from a fork
        if: github.event.action == 'labeled' && github.event.pull_request.head.repo.full_name != github.repository
        run: |
          echo "::error::The merge queue does not take pull requests from forks."
          exit 1
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - if: github.event.action == 'labeled'
        uses: kaiserarg/yonk/action/queue@main
        with:
          command: enqueue
          pr: ${{ github.event.pull_request.number }}
          head: ${{ github.event.pull_request.head.sha }}
      - if: github.event.action != 'labeled'
        uses: kaiserarg/yonk/action/queue@main
        with:
          command: dequeue
          pr: ${{ github.event.pull_request.number }}
  run:                         # after an enqueue, a push to main or by hand
    needs: entry
    if: ${{ !failure() && !cancelled() && (github.event_name != 'pull_request_target' || (github.event.action == 'labeled' && github.event.label.name == 'queue')) }}
    runs-on: ubuntu-latest
    concurrency: yonk-queue    # one run at a time
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: kaiserarg/yonk/action/queue@main
        with:
          command: run
          test-command: npm ci && yonk verify --base "$YONK_QUEUE_BASE"
```

**3. Try it before it lands anything.** `yonk queue run --watch-only` builds
and tests the queue as a real run does, and prints what would land and what
would be sent back, and why. It pushes nothing and leaves main, the queue and
the pull requests as they are. In a fresh clone, on an up-to-date main, queue
some pull requests locally (no `--remote`, so the queue stays in your clone):

```bash
git fetch origin pull/12/head:pr-12 pull/15/head:pr-15
yonk queue enqueue --pr 12 --head pr-12
yonk queue enqueue --pr 15 --head pr-15
yonk queue run --watch-only --test-cmd 'npm ci && npm test'
```

Every line it prints about the queue starts with `trial:`, such as
`trial: would send back #15: tests failed (exit status: 1)`, and its exit codes
are those of `yonk queue run`. The test command does run, so leave out one that
deploys or publishes. To see what the next run of a queue that is already on
GitHub would do, add `--remote origin` to `run`.

**4. Label a pull request** `queue`, and watch the workflow run.

The test command runs in a fresh worktree of the merge, so it must install what
the tests need. `yonk verify` runs only the tests the change affects; any other
command works too, such as `npm ci && npm test`. It gets three variables:
`YONK_QUEUE_BASE` (the main it was merged onto), `YONK_QUEUE_CANDIDATE` (the
merge) and `YONK_QUEUE_PRS` (the pull request numbers).

Five more inputs of the `run` step are worth knowing:

| Input | What it does |
| --- | --- |
| `max-batch` | Most pull requests in one batch (default 8). |
| `quick-command` | A cheap check, such as `npm run typecheck`, on each pull request before the full tests. One that fails it costs no full test run. |
| `strict-check` | `true` sends back a pull request that `yonk check` finds would break main, such as a call to a function that main has renamed. |
| `test-timeout` | Stops the test command, or the quick check, after this many seconds and counts it as a failure (default no limit). |
| `retries` | How many more times to test a pull request that failed on its own before it is sent back (default 1; see "Retries" below). |

If you already have a workflow that tests your repository, the queue can run
that instead of a command: see the next section.

## One commit per pull request

By default each pull request lands as a merge commit that keeps its commits.
Give the `run` step `method: squash` (or `yonk queue run --method squash`) to
put one commit per pull request on main instead, in queue order, so main stays
linear. The commit has the pull request's title and number, such as
`Add search (#12)`, its author, and `Co-authored-by` lines for everyone else who
wrote part of it. The commits are built before the tests, the tests run on the
last one, and main moves to exactly that commit.

A pull request that builds on one that already landed this way is merged as if
that one had landed with a merge commit, so what it changes or undoes there is
kept. For that, the last line of each commit names the head it was made from
(`Yonk-Queue: #12 ` and the commit). Keep it if you rewrite main.

Git doesn't know this when you update such a branch yourself: `git merge main`
there can bring back a line that a later pull request undid, as with any squash
merge. Read the pull request's diff after you update it, or rebase its own
commits onto main instead.

With `squash`, GitHub doesn't mark a landed pull request as merged, because its
commits are not on main. The Action comments where it landed and then closes it.
It closes only a pull request whose head is still the commit that landed: after
new commits it stays open, and the comment says so. If closing fails, the run
still succeeds, with a warning; close that one yourself, as after
`yonk queue run` from a terminal. Landing with `rebase` is not offered.

The Action takes the title with the label. From a terminal, pass it as in
`yonk queue enqueue --pr 12 --title 'Add search'`; without one the commit takes
the subject of the first commit.

## Test with your own workflow

Give the `run` step `test-workflow` instead of `test-command`, and the queue
starts that workflow on each merge. The merge lands only if the whole run
succeeds. If it fails, the report on the pull request names the failed jobs and
shows the end of their logs.

Use it when your tests need more than one command: several jobs, a matrix,
service containers, or a setup you don't want to keep in two places. Use
`test-command` when speed or cost matters more: with `yonk verify` it runs only
the affected tests. The Action refuses `test-workflow` together with
`test-command` or `quick-command`.

**1. Let the queue start the workflow.** Add `workflow_dispatch` to its
triggers, here in `.github/workflows/ci.yml`, and get that onto your default
branch first:

```yaml
on:
  pull_request:
  push:
    branches: [main]
  workflow_dispatch:           # lets the merge queue start it
```

**2. Change `yonk-queue.yml`:** add the permission `actions: write`, and name the
workflow in the `run` job. The `entry` job and the triggers stay as they are.

```yaml
permissions:
  contents: write              # push to main and refs/yonk/queue
  pull-requests: write         # comment on PRs and remove the label
  actions: write               # start the workflow that tests a merge
jobs:
  run:                         # after an enqueue, a push to main or by hand
    needs: entry
    if: ${{ !failure() && !cancelled() && (github.event_name != 'pull_request_target' || (github.event.action == 'labeled' && github.event.label.name == 'queue')) }}
    runs-on: ubuntu-latest
    concurrency: yonk-queue    # one run at a time
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: kaiserarg/yonk/action/queue@main
        with:
          command: run
          test-workflow: ci.yml
```

Know this before you switch:

- **Each batch costs one full CI run.** So does each part of a failing batch that
  is tested again, each retry, and the test of main when a pull request fails on
  its own. The `run` job waits meanwhile, and its minutes count too.
- **There is no pull request event.** The workflow runs on a temporary branch,
  `yonk-queue/<commit>`, with the event `workflow_dispatch`. A job with
  `if: github.event_name == 'pull_request'` is skipped, and the queue doesn't
  count a skipped job as a failure. `github.event.pull_request` and
  `github.base_ref` are empty.
- **A limit covers the whole run.** `test-timeout` includes the time the workflow
  waits for a runner. When it passes, the queue cancels the run.
- **Limit the `push` trigger to `main`,** as above. If you gave
  `actions/checkout` an app or personal token, a push to the temporary branch
  would otherwise start the workflow a second time.

## Permissions

| Permission | Needed to |
| --- | --- |
| `contents: write` | push the tested merge to main, and save the queue in `refs/yonk/queue` |
| `pull-requests: write` | write the comment, remove the label from a pull request that is sent back, taken out or refused, and close one that landed with `squash` |
| `actions: write` | start, and if needed cancel, the workflow in `test-workflow`; not needed without that input |

**Protected main.** The workflow's own token can't push to a main that requires
pull requests or status checks. Use the token of a GitHub App, or a personal
token, that is allowed to bypass the protection, and pass it to
`actions/checkout` as `token` in the `run` job.

**Workflows after a landing.** GitHub starts no `push` workflows for a push made
with the workflow's own token. If a deploy runs on pushes to main, you need an
app or personal token for that too.

### Forks: never run their code with a write token

The `run` job executes the code of the queued pull requests, and that job can
write to your repository. The test command doesn't get the token in its
environment, but the checkout leaves one on the runner's disk, where any code
in the job can find it. With `test-workflow` that code runs in your own workflow
instead, but on a branch of your repository, so with its secrets.

So **never queue a pull request from a fork.** The workflow above refuses them
in its first step; keep that step. `yonk queue enqueue` has no such check, so
don't queue a fork's commits by hand either.

To land a contribution from a fork, a maintainer reads the whole change, pushes
those commits to a branch in your own repository, and opens a pull request from
that branch. Test forks in a separate `pull_request` workflow, where GitHub
gives them a read-only token.

## The comment on a pull request

Each pull request gets one comment, which the queue updates in place:

| State | The comment says |
| --- | --- |
| Queued | "In the merge queue. This comment changes when the pull request lands or is sent back." |
| Landed | "Landed on `main` by the merge queue as", and the commit. |
| Sent back | "Sent back by the merge queue.", what to do next, and why: the failing tests and the end of their log, or the function and the pull request it conflicts with. |
| Taken out | "Taken out of the merge queue:", and why: it got new commits, or its base branch changed. |
| Not queued | "Not queued:", and the two branches: the pull request targets another branch than the queue's. |

In the last three states the pull request also loses the label. After "Sent
back": **fix it, push, then add the label again.**

A label counts only for the commits it was added to. If you push to a pull
request that is queued, the queue takes it out instead of landing the old commit
or one that nobody labeled. Add the label again to queue the new commits.

It also counts only for a pull request into the queue's branch. One into another
branch, such as `release` or the branch of a pull request it is stacked on, is
refused, and a queued one whose base branch changes is taken out. Change the base
branch to `main`, then add the label again.

A workflow you added earlier may lack this and ignore pushes and base changes.
Write it again with `yonk queue init --force`, or copy three lines from the
workflow above: `types`, the `if` of `entry`, and the `if` of its `dequeue` step.

The report on a pull request that is sent back is also in the terminal, for the
last 50 of them:

```bash
yonk queue status --remote origin --pr 3
```

```text
ejected #3: tests failed (exit status: 1)

**Tests failed after merging main**
```

The queue removes what looks like a secret from the log, but it can miss some,
and anyone who can read the repository can read the report. Don't print secrets
in tests.

## Retries

A pull request that fails on its own is tested once more before it is sent
back. If the second run passes, it lands, and the queue notes the flaky test:

```text
landed #4 as c93e3f8934 (flaky: passed on retry after tests failed (exit status: 1))
```

To change that, or to stop tests that hang, set the Action's `retries` and
`test-timeout` inputs. If you run the queue yourself, use the flags:

```bash
yonk queue run --remote origin --retries 2 --test-timeout 900 --test-cmd "npm ci && npm test"
```

## When main is broken

If a pull request fails, the queue tests main itself before it blames anyone. If
main fails too, nobody is sent back. The pull requests are held: they keep their
place and their label, and their comments don't change. The `run` job fails with
exit code 3, and the status says why:

```bash
yonk queue status --remote origin
```

```text
main is broken at 886292a831: tests failed (exit status: 1)
```

Repair main in one of two ways:

- **Through the queue:** label the pull request with the fix. It passes, so it
  lands, and the held ones are tested again on the repaired main.
- **Directly:** push the fix to main. That push starts the workflow, which
  tests the held pull requests again.

If main was only flaky, start the workflow again by hand:

```bash
gh workflow run yonk-queue.yml
```

## Leave the queue

Remove the label, or close the pull request. From a terminal:

```bash
yonk queue dequeue --remote origin --pr 7
```

New commits and a new base branch take it out too (see "The comment on a pull
request").

If the tests of that pull request have already started, it still lands when they
pass. What lands is the commit that was queued, without later ones.

## Agents: queue, wait, fix

An agent that has pushed its branch and opened pull request 12 from it can land
it without a person. It needs push access, and `gh` signed in:

```bash
yonk queue enqueue --remote origin --pr 12 --head HEAD
gh workflow run yonk-queue.yml
yonk queue wait --remote origin --pr 12 --timeout 3600
```

An agent can add the `queue` label instead of the first two commands. The label
takes a moment to queue the pull request, so tell `yonk queue wait` how long to
wait for it to join:

```bash
gh pr edit 12 --add-label queue
yonk queue wait --remote origin --pr 12 --join-timeout 300 --timeout 3600
```

It exits with 2 if the pull request isn't queued within that time. With
`--join-timeout`, only what happens from the start of the wait counts: a pull
request that was sent back earlier and labeled again is waiting to join. So a
result that is already there when the wait starts is not reported; `yonk queue
status --remote origin --pr 12` shows it.

A pull request queued from the terminal has no label, so a push doesn't take it
out: the queue would land the old commit. Before you push to it again, run
`yonk queue dequeue --remote origin --pr 12`.

`yonk queue wait` blocks until there is an outcome, and its exit code says which:

| Exit code | Meaning | What the agent does |
| --- | --- | --- |
| 0 | Landed. It prints the commit. | Goes on to the next task. |
| 1 | Sent back, with the reason, or taken out of the queue. | Reads `yonk queue status --remote origin --pr 12`, fixes, pushes, and runs the three commands again. |
| 2 | An error, such as a pull request that was never queued, or not queued within `--join-timeout`. | Reads the message. |
| 3 | `--timeout` passed; it is still queued. | Waits again, or checks whether main is broken. |

Add `--json` for a machine-readable answer. An agent that doesn't want to block
can go on working and ask later what became of everything it queued from this
clone:

```bash
yonk queue status --mine
```

You can paste this into your agent's instructions:

> When your pull request is ready, queue it with `yonk queue enqueue --remote
> origin --pr <number> --head HEAD`, start the queue with `gh workflow run
> yonk-queue.yml`, then run `yonk queue wait --remote origin --pr <number>
> --timeout 3600`. If it exits with 1, fix what it prints, push, and do this
> again. Before you push to a pull request that is still queued, run `yonk queue
> dequeue --remote origin --pr <number>`. Never queue a pull request from a fork.

Every command and flag is in [the CLI reference](../CLI.md#yonk-queue).
