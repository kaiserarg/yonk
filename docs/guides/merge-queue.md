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
    inputs:                      # the Yonk GitHub App names the pull request to queue
      pr:
        description: Pull request to queue
      head:
        description: Its head commit
permissions:
  contents: write              # push to main and refs/yonk/queue
  pull-requests: write         # comment on PRs and remove the label
env:
  YONK_APP: 'false'              # 'true' with the Yonk GitHub App: it queues a labelled PR once its required checks and reviews are done
jobs:
  entry:                       # label added: enqueue; removed, PR closed, new commits or new base: dequeue
    if: inputs.pr != '' || github.event.action == 'closed' || github.event.label.name == 'queue' || ((github.event.action == 'synchronize' || (github.event.action == 'edited' && github.event.changes.base)) && contains(github.event.pull_request.labels.*.name, 'queue'))
    runs-on: ubuntu-latest
    concurrency: yonk-queue-pr-${{ github.event.pull_request.number || inputs.pr }}
    steps:
      - name: Refuse a pull request from a fork
        if: github.event.action == 'labeled' && github.event.pull_request.head.repo.full_name != github.repository
        run: |
          echo "::error::The merge queue does not take pull requests from forks."
          exit 1
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - name: Check that the pull request is as the App saw it
        if: env.YONK_APP == 'true' && inputs.pr != ''
        env:
          GH_TOKEN: ${{ github.token }}
          PR: ${{ inputs.pr }}
          HEAD: ${{ inputs.head }}
        run: |
          now=$(gh pr view "$PR" --repo "$GITHUB_REPOSITORY" --json state,headRefOid,baseRefName,isCrossRepository,labels --jq '[.state, .headRefOid, .baseRefName, .isCrossRepository, any(.labels[]; .name | ascii_downcase == "queue")] | @tsv')
          if [ "$now" != "$(printf 'OPEN\t%s\t%s\tfalse\ttrue' "$HEAD" "$GITHUB_REF_NAME")" ]; then
            echo "::error::#$PR is closed, unlabelled, from a fork or has moved since it was checked: not queued."
            exit 1
          fi
      - if: (env.YONK_APP == 'true' && inputs.pr != '') || (env.YONK_APP != 'true' && github.event.action == 'labeled')
        uses: kaiserarg/yonk/action/queue@main
        with:
          command: enqueue
          pr: ${{ github.event.pull_request.number || inputs.pr }}
          head: ${{ github.event.pull_request.head.sha || inputs.head }}
      - if: github.event_name == 'pull_request_target' && github.event.action != 'labeled'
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
          # Off by default. Read "Test several batches at once" in the guide first.
          # parallel: 4
          # adaptive-batch: true
```

With the Yonk GitHub App, set `YONK_APP: 'true'` in the workflow. A labelled
pull request then joins the queue only once its branch's required checks and
approvals are in and no requested change is unanswered: the App's "Yonk queue"
check says what is missing, and the App starts this workflow for the commit that
it looked at. Without the App, leave it `'false'`: the label queues the pull
request.

**3. Try it before it lands anything.** Under the `run` step's `with:`, add
`watch-only: true` and, because it needs version 0.0.1-beta.2 or newer,
`version: 0.0.1-beta.2` (an older one stops the run with an error; skip this
step then).

Then label pull requests `queue` as in step 4. The run builds and tests them as
a real one does, and the [comment](merge-queue.md#the-comment-on-a-pull-request)
on each says "Trial: this would have landed" or "Trial: this would have been
sent back", and why. Nothing is pushed to main or saved to the queue, no label
is removed and no pull request is closed. `fix-command`, `after-landing` and
`report-url` do nothing. The test command does run, so leave out one that
deploys or publishes; with `test-workflow`, the queue still pushes its temporary
branch and starts that workflow.

- **Each head is tried once per commit of main.** The comment remembers both, in
  a line that GitHub doesn't show. To try the same head again, remove the label
  and add it again.
- **Only what is tried in the same run is tested together.** A pull request that
  was tried earlier is not on main, so a later trial can't see a conflict with
  it. The comment names the pull requests it was tested with.
- **Before you turn it off, remove the label** from pull requests that should
  not land yet. They are still queued, so the first real run lands those that
  pass. Then remove `watch-only`, or set it to `false`; any other value stops the
  run, so a typo never lands anything.

You can also try it in a terminal, without the workflow. From version
0.0.1-beta.2, `yonk queue run --watch-only` prints what would land and what
would be sent back, and why. In a fresh clone, on an up-to-date main, queue some
pull requests locally (no `--remote`, so the queue stays in your clone):

```bash
git fetch origin pull/12/head:pr-12 pull/15/head:pr-15
yonk queue enqueue --pr 12 --head pr-12
yonk queue enqueue --pr 15 --head pr-15
yonk queue run --watch-only --test-cmd 'npm ci && npm test'
```
<!-- needs 0.0.1-beta.2 -->

Every line it prints about the queue starts with `trial:`, such as
`trial: would send back #15: tests failed (exit status: 1)`, and its exit codes
are those of `yonk queue run`. To see what the next run of a queue that is
already on GitHub would do, add `--remote origin` to `run`.

**4. Label a pull request** `queue`, and watch the workflow run. In a public
repository, first [allow its events](merge-queue.md#public-repositories).

The test command runs in a fresh worktree of the merge, so it must install what
the tests need. `yonk verify` runs only the tests the change affects; any other
command works too, such as `npm ci && npm test`. It gets three variables:
`YONK_QUEUE_BASE` (the main it was merged onto), `YONK_QUEUE_CANDIDATE` (the
merge) and `YONK_QUEUE_PRS` (the pull request numbers).

Before any test, the queue compares blob ids and modes and stops with an error,
landing nothing, unless every file that no pull request of the batch changed is
as on main, and every file that one alone changed (and main did not) is as in
that pull request (renamed files and pull requests with several merge bases are
left to Git).

Six more inputs of the `run` step are worth knowing:

| Input | What it does |
| --- | --- |
| `max-batch` | Most pull requests in one batch (default 8). |
| `quick-command` | A cheap check, such as `npm run typecheck`, on each pull request before the full tests. One that fails it costs no full test run. |
| `strict-check` | `true` sends back a pull request that `yonk check` finds would break main, such as a call to a function that main has renamed. |
| `test-timeout` | Stops the test command, or the quick check, after this many seconds and counts it as a failure (default no limit). |
| `retries` | How many more times to test a pull request that failed on its own before it is sent back (default 1; see "Retries" below). |
| `ci-changes` | `send-back` sends back a pull request that changes your workflows, for a person to land (default `allow`; see [below](merge-queue.md#pull-requests-that-change-your-workflows)). |

If you already have a workflow that tests your repository, the queue can run
that instead of a command: see the next section.

## Public repositories

Since December 2, 2026, GitHub
[blocks `pull_request_target` by default](https://blog.github.com/changelog/2026-12-02-github-actions-will-block-pull-request-target-by-default-in-affected-public-repo/)
in public repositories, so the label does nothing until an Actions policy allows
the event. Private and internal repositories are not affected. Create the policy
once, as an admin of the repository:

```bash
gh api --method POST 'repos/{owner}/{repo}/actions/policies' \
  -H 'X-GitHub-Api-Version: 2026-03-10' --input - <<'EOF'
{
  "name": "Yonk queue",
  "enforcement": "active",
  "conditions": {
    "workflow_path": { "include": [".github/workflows/yonk-queue.yml"], "exclude": [] }
  },
  "rules": [
    {
      "type": "restrict_action_events",
      "parameters": { "allowed_events": ["pull_request_target", "push", "workflow_dispatch"] }
    }
  ]
}
EOF
```

It covers only `yonk-queue.yml`, and lists every event that file starts on: if
you add one under `on:`, add it to `allowed_events` too. Blocked runs are listed
under **Policy insights**, below the Actions policies page in the repository's
settings.

Why allow it here: the event runs the workflow from your default branch, so a
pull request can't change it. The `entry` job never checks out or runs the pull
request's code, and its first step refuses to queue a fork. The `run` job does
run the code of queued pull requests with a write token, so label only those you
trust that far (see "Forks" under "Permissions" below).

## One commit per pull request

By default each pull request lands as a merge commit that keeps its commits.
From version 0.0.1-beta.2, give the `run` step `method: squash` (or
`yonk queue run --method squash`) to put one commit per pull request on main instead, in queue order, so main stays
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
env:
  YONK_APP: 'false'              # 'true' with the Yonk GitHub App: it queues a labelled PR once its required checks and reviews are done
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

- **A pull request can change its own tests.** GitHub runs the copy of the
  workflow in the merge, so a pull request that empties a job in `ci.yml` passes.
  By default it lands, and its comment says so: see the next section.

## Pull requests that change your workflows

A pull request that changes a file in `.github/workflows/` or `.github/actions/`
can weaken the tests that decide whether it lands. The `ci-changes` input of the
`run` step (`yonk queue run --ci-changes`) says what the queue does with one:

| Value | What happens |
| --- | --- |
| `allow` (default) | It lands like any other. Its comment and the log of the run name the files and say that the tests ran with its own version of them. |
| `send-back` | It is sent back before any test, and the comment names the files. A person reviews and lands it by hand. |

From version 0.0.1-beta.2. It works the same with `test-command`. Each pull
request is compared alone with the main it branched from, so one is never sent
back for another's change. Added, deleted and renamed files count, and so do
changed file modes. If the files can't be compared, `send-back` sends the pull
request back.

It doesn't cover a change to the test scripts, or to any other file outside those
two folders, that the workflow calls.

## Permissions

| Permission | Needed to |
| --- | --- |
| `contents: write` | push the tested merge to main, and save the queue in `refs/yonk/queue` |
| `pull-requests: write` | write the comment, remove the label from a pull request that is sent back, taken out or refused, and close one that landed with `squash` |
| `actions: write` | start, and if needed cancel, the workflow in `test-workflow`, and start the one in `after-landing`; not needed without those inputs |
| `id-token: write` | sign the reports to `report-url`; not needed without that input |

**Protected main.** The workflow's own token can't push to a main that requires
pull requests or status checks. Use the token of a GitHub App, or a personal
token, that is allowed to bypass the protection, and pass it to
`actions/checkout` as `token` in the `run` job.

### Workflows after a landing

GitHub starts no `push` workflows for a push made with the workflow's own token,
so a deploy that runs on pushes to main doesn't run after the queue lands. It
does start a `workflow_dispatch` workflow
([GitHub's docs](https://docs.github.com/en/actions/concepts/security/github_token)),
so let the queue start your deploy. No other token is needed.

1. Add `workflow_dispatch:` under `on:` in your deploy workflow, here
   `.github/workflows/deploy.yml`, next to its `push:` trigger, and get that
   onto your default branch.
2. In `yonk-queue.yml`, add `actions: write` under `permissions:`.
3. In the same file, give the `run` step the input `after-landing: deploy.yml`,
   under `with:`.

A run that lands at least one pull request starts the workflow once, on main, at
the end of the run, also if the run failed or was cancelled after the landing. A
run that lands nothing doesn't start it. The event is `workflow_dispatch`, not
`push`, so a step or job with `if: github.event_name == 'push'` is skipped. If
the start fails, the run still succeeds or fails as it would have, and a warning
says what is missing: the trigger, the permission or the file.

**Use one or the other.** If an app or personal token pushes to main (one you
pass to `actions/checkout`), `push` workflows start as well: leave out
`after-landing`, or the deploy runs twice.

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
| Trial | "Trial: this would have landed", "Trial: this would have been sent back" or, if main itself fails, "Trial: this would have waited in the queue", and why. Only with `watch-only`; the pull request stays open, labeled and queued. |

After "Sent back", "Taken out" and "Not queued" the pull request also loses the
label. After "Sent back": **fix it, push, then add the label again.**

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

## Test several batches at once

By default the queue tests one batch at a time. With `--parallel N` it tests up
to N, each built on the one before it. When the first passes and lands, main is
exactly the commit the second was built on, so the second lands as tested, with
no rebuild:

```bash
yonk queue run --remote origin --parallel 4 --test-cmd "npm ci && npm test"
```
<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2. In the Action, give the `run` step `parallel: 4`.
With an older release it warns and tests one batch at a time.

**It saves waiting, not test runs.** Four batches that pass can land in about
the time of one test run, if the machine can take four at once. It only helps
when more pull requests wait than one batch takes (more than `max-batch`), or
when a failed batch is split, whose halves are then tested side by side. Pull
requests that change the same function or file are never tested side by side, and one
that joins while tests run is picked up when one of them ends.

Batches still land in order, one at a time, and only a commit that passed lands.
A batch built on one that fails is thrown away, even if it passed, and nobody is
blamed for a failure until what it was built on is main. While main is broken,
one batch runs at a time. The log shows the batch that lands next.

### Shared ports, databases and caches

The test commands run side by side on one machine, each in a worktree of its
own. **What they share outside it can collide**: a port, a database, a build
cache such as one `CARGO_TARGET_DIR`. A collision looks like a failing test and
can send back a good pull request. Each command gets `YONK_QUEUE_SLOT`, a number
from 0 to N-1 that no other command has at the same time, so give each slot its
own:

```bash
PORT=$((3000 + ${YONK_QUEUE_SLOT:-0})) \
  DATABASE_URL="postgres:///app_test_${YONK_QUEUE_SLOT:-0}" npm test
```

The quick check and the test of main get the variable too. It is set only with
`--parallel` above 1. `yonk verify` needs nothing for its own records.

With `test-workflow`, each batch is a run of your workflow, and N of them run at
once on your runners. A `concurrency` group in it that doesn't include
`github.ref` makes them wait for or cancel each other. A batch that is thrown
away has its run cancelled.

### What it can cost

At most N test commands run at once. While every batch passes and main doesn't
move, no run is thrown away. Otherwise, at most:

| What happens | Runs thrown away |
| --- | --- |
| A batch fails | N-1, those built on it |
| Something else pushes to main | N, all of them |
| A pull request is taken out or gets new commits, or an urgent one arrives | N-1 |

A batch is also planned earlier than one at a time, so a pull request that
arrives meanwhile may need a later batch, and a run, of its own.

With `test-command` the extra runs load the same runner, and cost minutes only
as far as the job takes longer. With `test-workflow` each is a full CI run that
you pay for. `yonk queue run --max-steps` limits the batches one run starts,
those thrown away included. Start with 2, and go past 4 only after you have
seen it pay off.

### Smaller batches when tests often fail

A big batch that fails has to be split, and each part tested again. With
`--adaptive-batch` (the Action's `adaptive-batch: true`), the queue looks at the
last 20 pull requests that landed or failed their tests, and makes batches, and
the number tested at once, smaller the more of them failed:

| Failed, of the last 20 | Most pull requests in a batch | Most batches at once |
| --- | --- | --- |
| 0 | `max-batch` | N |
| 1 | 4 | 4 |
| 2 | 3 | 3 |
| 3 | 2 | 3 |
| 4 or 5 | 2 | 2 |
| 6 to 10 | 1 | 2 |
| 11 or more | 1 | 1 |

`max-batch` and N stay the ceilings. Conflicts, `yonk check` and the quick check
cost no full test run, so they aren't counted. The sizes grow back as pull
requests that pass push the failures out. With fewer than 20 in the record, one
failure weighs more.

```bash
yonk queue run --remote origin --parallel 4 --adaptive-batch --test-cmd "npm ci && npm test"
```
<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2.

**It can cost runs too.** It throws none away, but pull requests that would pass
are tested in smaller batches: with 6 or more failures in the last 20, one each,
so up to `max-batch` times as many runs (8 by default) until the failures drop
out.

## Let your agent repair it

A pull request that is sent back waits until someone looks. The queue can start
your own coding agent on it instead:

```bash
yonk queue run --remote origin --fix-command './ci/repair.sh'
```

<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2.

In the Action, set `fix-command` (and `fix-timeout`) on the `run` step. There
are no repairs unless you do. Yonk itself calls no AI model and has no key: the
command is yours, and so is its account.

> **Warning: the command runs with the rights of the job, on the pull request's
> code.** It can read the token that `actions/checkout` left on the runner,
> which can write to your repository, and every variable of the step, such as
> your agent's API key. The pull request's files, including instructions and
> settings that your agent reads from a repository, can steer it. A variable set
> on the `run` step is also in the environment of the test command. Use it only
> where you trust everyone who can get a pull request queued, with a key that
> has a spending limit.
>
> **Nobody reviews a repair before it lands.** If the repaired head passes the
> queue's checks, it goes to main, even if the pull request was approved before
> those commits existed.

It runs when a pull request is sent back for a conflict, a finding of
`strict-check`, or a failed or timed-out test or quick check:

- The command runs with `sh -c` in a throwaway worktree of the pull request's
  head. On stdin it gets what `yonk queue status --pr N --json` prints,
  including the failing tests and the end of their log. `YONK_QUEUE_PRS` is the
  number, and `YONK_QUEUE_BASE` is main: `git merge "$YONK_QUEUE_BASE"` there
  shows a conflict to solve.
- To offer a repair it commits and exits 0. It needs a Git name and email, such
  as `GIT_AUTHOR_NAME`, `GIT_AUTHOR_EMAIL`, `GIT_COMMITTER_NAME` and
  `GIT_COMMITTER_EMAIL`. Uncommitted changes are thrown away. It should merge,
  not rebase or amend: a repair is pushed only if it adds to the head that was
  sent back, never by force.
- Yonk pushes the commits to the pull request's branch and queues the new head,
  which goes through every check like any other.
- After `fix-timeout` seconds (default 900), the command is stopped with
  everything it started. On systems other than Linux, a process that moved to a
  session of its own can survive that. The queue waits while the command runs.

**One repair per pull request.** If the repaired head is sent back too, it stays
out. Someone has to queue it again, by adding the label, before another repair.

**Nothing is pushed** if:

- the pull request is from a fork, or no single branch of the repository is at
  its head (the command doesn't even run). It never pushes to the queue's own
  branch;
- the command fails, runs out of time, makes no commit or rewrites history;
- the branch moved meanwhile;
- the pull request was queued or dequeued meanwhile, as when it is closed.

The comment on the pull request says that a repair was tried and what became of
it, and so does `yonk queue status --pr N`. An agent that waits with `yonk queue
wait` is told "sent back" while the repair still runs; if it pushes first, the
repair is dropped.

A push made with the workflow's own token starts no workflows, so the pull
request's own checks don't run on the repair. The queue still tests it before it
lands. `fix-command` can't be combined with `test-workflow`.

## Rules for what may land

The queue obeys `.yonk/policy.json`, the rules `yonk policy check` reads, as
committed on the current tip of main. So a pull request can't loosen the rules
it is judged by. Without the file, nothing is refused.

```json
{ "rules": [
  { "name": "no-agent-payments", "effect": "deny", "actors": ["agent"],
    "paths": ["payments/"], "message": "agents can't change payments/" },
  { "name": "policy-is-for-people", "effect": "deny", "actors": ["agent"],
    "paths": [".yonk/"] }
] }
```

- Before a batch is built, each pull request is judged by what it changed since
  it forked from main: the paths, and the functions and classes in them. A
  renamed file counts as deleted and added.
- The merge is judged again, so an edit that follows a file main has moved into
  a protected directory is caught. Both are checked once more before main moves.
- A denied pull request is sent back with the rule's name and message. `yonk
  queue status --pr N` and `yonk queue stats` count it as `policy`. No repair
  command runs for it.
- `review` rules send the pull request back too, saying that a person has to
  approve it. The queue can't take an approval yet, so a person lands it some
  other way.
- Every pull request is an agent's unless it was queued with `yonk queue enqueue
  --actor human`. The queue takes that word: whoever can push can write the
  queue. The workflow above queues everything as an agent's.
- A policy that can't be read, such as invalid JSON, stops the run with an error
  and nothing lands. Protect `.yonk/`, and repair a broken policy by pushing to
  main directly.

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

## Report batches to a server you choose

Set `report-url` on the `run` step to send what became of each batch to a
server your team chooses, for a dashboard or your own records. It is empty by
default, and then nothing is sent.

In the workflow above, add to the `run` job:

- `report-url: https://reports.example.com/api/v1/batches` under the `with` of
  the queue step.
- The permission `id-token: write`, needed only for this. A job's `permissions`
  replace those of the workflow, so give the job all of them: `contents: write`,
  `pull-requests: write`, `id-token: write`, and with `test-workflow` also
  `actions: write`.

Without the Action, the option is `yonk queue run --report-url URL`, in a
GitHub Actions job.

After each batch, the queue sends one `POST` to that address with this JSON and
nothing else: no diff, no file name or content, no title and no log.

```json
{
  "version": 1,
  "base": "4f0c…",
  "candidate": "9a1e…",
  "result": "landed",
  "pull_requests": [{ "number": 7, "head": "c3b2…" }],
  "started_at": 1767100000,
  "finished_at": 1767100090
}
```

| Field | Value |
| --- | --- |
| `version` | `1`, the version of this format |
| `base` | the commit of main that the batch was built on |
| `candidate` | the commit of the merge that was built to be tested; `null` if none was built for exactly these pull requests |
| `result` | `landed`; `split` (the batch failed and is tried in halves); `ejected` (the pull request is sent back); `held` (it keeps its place because main is broken); `moved` (main moved, so the batch is built again); or `error` (the run failed during the batch) |
| `pull_requests` | each pull request's `number`, and its `head`, the commit of it that was in the batch |
| `started_at`, `finished_at` | when the queue started and finished with the batch, in Unix seconds |

Commit ids are written in full.

**Who sent it.** The request has `Authorization: Bearer <token>`, an OIDC token
that GitHub Actions signs for this job, with the address in `report-url` as its
audience. GitHub puts the repository, the workflow and the run in that token;
they are not in the JSON. The server should check GitHub's signature, the
audience and the repository before it believes a report. The address must use
`https`, and redirects are not followed.

**The tests don't get the token.** With `report-url` set, the queue takes the
two variables that create OIDC tokens (`ACTIONS_ID_TOKEN_REQUEST_URL` and
`ACTIONS_ID_TOKEN_REQUEST_TOKEN`) out of the environment of the test and quick
commands. So tests that sign in somewhere with OIDC can't do that in this job;
move them to a workflow of their own with `test-workflow`. This is no wall
against hostile code, which runs as the same user as the queue: `id-token:
write` is a right of the whole job.

**When the server fails.** A report gets 10 seconds. If the server is down, slow
or answers with an error, the run prints a warning and goes on: it never fails
the run or changes what lands, and the report is not sent again. A run with
`--watch-only` sends none.

## Keep a record of every landing

With `--record`, the queue writes one entry to an audit log for each pull
request that lands or is sent back. It is off by default, and the Action has no
input for it yet.

```bash
yonk queue enqueue --remote origin --pr 7 --by alice
yonk queue run --remote origin --record
yonk audit --remote origin
yonk audit verify --remote origin
```
<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2.

An entry holds:

- who queued the pull request: the name given with `yonk queue enqueue --by
  NAME`, or else `agent`, or the `human` or `bot` that it was queued as. The
  queue takes that word.
- its number, its branch and the target. The branch of a fork, or one that has
  moved on, is written as `refs/pull/7/head`.
- the commit it became on the target, or its own head if it was sent back.
- the files it changed.
- each check, with its result and time: `tests`, `quick check` (`--quick-cmd`)
  and `yonk check` (`--strict-check`). A retry is an entry of its own. In a
  batch, the tests ran on all its pull requests together.
- the rules of `.yonk/policy.json` that applied to it, `allow` rules included.
- `landed`, or `rejected` with the reason.
- who approved it, once the queue can take approvals. Until then this is left
  out.

It holds no code, no diff and no test output. A finding of `yonk check` is
counted, not quoted. Paths, branch names and the messages of your policy's rules
are in it, and whoever can read the repository can read them.

**Where it is.** With `--remote`, the log is in the ref `refs/yonk/audit` of that
remote, since the disk of a CI runner is thrown away. It is pushed together with
main by one `git push --atomic`: no landing without its entry, and no entry
without its landing. If main or the log moved meanwhile, nothing lands, and the
batch is built and tested again. The entry of a pull request that is sent back
is pushed right after the queue is saved; if that fails, the run stops with an
error. Without `--remote`, the log is `yonk/audit.jsonl` in the repository's Git
directory.

**What `verify` finds.** Each entry holds the hash of the one before it, so a
changed, removed or added one is found, and the queue lands nothing on a log
that is broken. Each commit of the ref also names the last entry of its time, so
a log that was written anew on top of the old one is found too. Whoever can
force-push `refs/yonk/audit` can replace it together with its history: only a
clone that read the log before can tell. So run `yonk audit verify --remote
origin` now and then in a clone you keep.

## Leave the queue

Remove the label, or close the pull request. From a terminal:

```bash
yonk queue dequeue --remote origin --pr 7
```

New commits and a new base branch take it out too (see "The comment on a pull
request").

If the tests of that pull request have already started, it still lands when they
pass. What lands is the commit that was queued, without later ones. With
`parallel`, that holds for the batch that lands next; the run of a later batch
with that pull request is cancelled.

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
wait for it to join (`--join-timeout`, from version 0.0.1-beta.2):

```bash
gh pr edit 12 --add-label queue
yonk queue wait --remote origin --pr 12 --join-timeout 300 --timeout 3600
```
<!-- needs 0.0.1-beta.2 -->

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
