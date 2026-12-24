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
npm i -g yonk-cli      # or: cargo install yonk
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
    types: [labeled, unlabeled, closed]
  push:
    branches: [main]
  workflow_dispatch:
permissions:
  contents: write              # push to main and refs/yonk/queue
  pull-requests: write         # comment on PRs and remove the label
jobs:
  entry:                       # label added: enqueue; removed, or PR closed: dequeue
    if: github.event.action == 'closed' || github.event.label.name == 'queue'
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
      - if: github.event.action == 'unlabeled' || github.event.action == 'closed'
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

**3. Label a pull request** `queue`, and watch the workflow run.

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

## Permissions

| Permission | Needed to |
| --- | --- |
| `contents: write` | push the tested merge to main, and save the queue in `refs/yonk/queue` |
| `pull-requests: write` | write the comment, and remove the label from a pull request that is sent back |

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
in the job can find it.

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

A pull request that is sent back also loses the label. **Fix it, push, then add
the label again.** That holds for any push: the queue lands the commit that was
labeled, not later ones. If you push while the pull request is queued, remove
the label and add it again.

The same report is in the terminal, for the last 50 pull requests sent back:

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

If the tests of that pull request have already started, it still lands when they
pass.

## Agents: queue, wait, fix

An agent that has pushed its branch and opened pull request 12 from it can land
it without a person. It needs push access, and `gh` signed in:

```bash
yonk queue enqueue --remote origin --pr 12 --head HEAD
gh workflow run yonk-queue.yml
yonk queue wait --remote origin --pr 12 --timeout 3600
```

Enqueue from the terminal rather than with the label here: `yonk queue wait`
fails if the pull request isn't in the queue yet, and the label takes a moment
to put it there.

`yonk queue wait` blocks until there is an outcome, and its exit code says which:

| Exit code | Meaning | What the agent does |
| --- | --- | --- |
| 0 | Landed. It prints the commit. | Goes on to the next task. |
| 1 | Sent back, with the reason, or taken out of the queue. | Reads `yonk queue status --remote origin --pr 12`, fixes, pushes, and runs the three commands again. |
| 2 | An error, such as a pull request that was never queued. | Reads the message. |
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
> again. Never queue a pull request from a fork.

Every command and flag is in [the CLI reference](../CLI.md#yonk-queue).
