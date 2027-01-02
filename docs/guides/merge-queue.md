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

Begin with a trial: the queue tests the pull requests you label and comments
what would have happened, and nothing lands. `yonk queue init` writes the
workflow for it, with your main branch, toolchains and test command:

```bash
yonk queue init --watch-only
```

<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2.

It is the workflow of step 2 with the trial's lines of step 3, so after it, commit
the file and do steps 1 and 4. To set it up by hand, do all four.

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
    inputs:                      # a run started for one pull request
      pr:
        description: Pull request to queue
      head:
        description: Its head commit
permissions:
  contents: write              # push to main and refs/yonk/queue
  pull-requests: write         # comment on PRs and remove the label
env:
  YONK_APP: 'false'              # 'true': the label queues nothing; a run started for the pull request does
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
      - name: Check that the pull request is as it was when this run was asked for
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
          # Only try the queue, and land nothing (needs `version: 0.0.1-beta.2`).
          # watch-only: true
```

**3. Try it before it lands anything.** Under the `run` step's `with:`, add
`watch-only: true` and, because it needs version 0.0.1-beta.2 or newer,
`version: 0.0.1-beta.2`. While that release isn't out, no release has the input
and the run fails without landing anything. Skip this step then.

A trial with a `test-command` needs no right to push to main, so
`yonk queue init --watch-only` also gives the `run` job its own `permissions`:
`contents: read` and `pull-requests: write`. With `test-workflow` the job keeps
its rights, because the queue pushes a temporary branch.

Then label pull requests `queue` as in step 4. The run builds and tests them as
a real one does, and the [comment](merge-queue.md#the-comment-on-a-pull-request)
on each says "Trial: this would have landed" or "Trial: this would have been
sent back", and why. Nothing is pushed to main or saved to the queue, no label
is removed and no pull request is closed. `fix-command` and `after-landing` do
nothing. The test command does run, so leave out one that deploys or publishes;
with `test-workflow`, the queue still pushes its temporary branch and starts
that workflow. With `report-url`, the server you chose gets each result too, as
[Report batches to a server you choose](merge-queue.md#report-batches-to-a-server-you-choose)
describes.

A trial can't show everything: each head is tried once for each commit of main,
and a conflict with a pull request that was tried in an earlier run isn't seen.

- **Each head is tried once per commit of main.** The comment remembers both, in
  a line that GitHub doesn't show. To try the same head again, remove the label
  and add it again.
- **A pull request that needs an approval is not tried without one.** If a
  [`review` rule](merge-queue.md#rules-that-ask-for-a-review) matches it, its
  comment says "Trial: this would wait for a person's approval" and names the
  rule. The first trial after the approval tests it.
- **Only what is tried in the same run is tested together.** A pull request that
  was tried earlier is not on main, so a later trial can't see a conflict with
  it. The comment names the pull requests it was tested with.
- **Before you turn it off, remove the label** from pull requests that should
  not land yet. They are still queued, so the first real run lands those that
  pass. Then remove `watch-only`, or set it to `false`; any other value stops the
  run, so a typo never lands anything. If you gave the `run` job
  `contents: read`, change that to `contents: write` too, or remove the job's
  `permissions`.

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

## Coming from Mergify

`yonk queue init --from-mergify` reads your Mergify configuration file and
writes the Yonk workflow for it:

```bash
yonk queue init --from-mergify
```

<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2.

It reads the first of `.mergify.yml`, `.mergify.yaml`, `.mergify/config.yml`,
`.mergify/config.yaml`, `.github/mergify.yml` and `.github/mergify.yaml`, or the
file you name after the flag. It uses no network, and never changes that file.

It carries over what has a match: the branch and the label that the queue's
conditions name, `batch_size`, `max_parallel_checks`, `merge_method` (`merge`
or `squash`), `checks_timeout` and `max_checks_retries`. If one workflow of your
repository with a `workflow_dispatch` trigger has a job for every
`check-success` condition, the queue tests with that workflow. Then it prints
every rule it read in three lists: carried over, done another way in Yonk, and
not possible, with what you would lose. A key it doesn't know is in the third.

The queue is made from the rule named `default`, or else the first one. Files
that `extends` names are not read.

The workflow is a [trial](merge-queue.md#set-it-up): it has `watch-only: true`
and lands nothing. Before you turn landing on, stop Mergify's queue for that
branch. Both must not land on one branch at the same time.

## Check your setup

A missing label, a blocked event or a main that the workflow can't push to all
look the same: nothing happens. `command: doctor` looks for those mistakes. Add
this as `.github/workflows/yonk-doctor.yml` on your default branch:

```yaml
name: Yonk queue doctor
on: workflow_dispatch
permissions:
  contents: read
  pull-requests: read
jobs:
  doctor:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: kaiserarg/yonk/action/queue@main
        with:
          command: doctor
```

Start it with `gh workflow run yonk-doctor.yml`, or under **Actions** in your
repository. It changes nothing, and prints one line per check, also on the run's
summary page:

- `ok`;
- `problem`, with the fix. The run then fails;
- `can't tell`, with the reason. Classic branch protection is always one of
  these, because reading it takes administration rights. If the workflow's token
  may not read the event policies of a public repository, give the step a
  `token` that may.

It checks the label, the queue workflow, the event policy of a public
repository, `test-workflow`, the rulesets on main (also whether the queue can
check the approvals that they require) and on the `yonk-queue/` branches, the names of required checks, and whether the queue can be read and
main is held as broken. For a paused queue it also says who paused it and why,
as an `ok` line: a pause is no setup mistake. It takes `main`, `label` and `test-workflow` from your
queue workflow where they are written out there.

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

With either method, each commit also says which version of Yonk built it, so
`git log --grep 'Yonk-Version: 0.0.1'` lists what that version landed.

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

`yonk queue init` writes this setup for you, with your CI workflow's file name:

```bash
yonk queue init --test-workflow ci.yml
```

<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2.

It writes `yonk-queue.yml` as in step 2 below, and only reads `ci.yml`. If that
file has no `workflow_dispatch` trigger, it prints the lines of step 1 for you to
add and writes nothing. It warns about jobs that only run on `pull_request` and
about a `push` trigger that isn't limited to branches. It won't replace a
`yonk-queue.yml` you already have unless you say so, and can show the file first:

```bash
yonk queue init --test-workflow ci.yml --dry-run
yonk queue init --test-workflow ci.yml --force
```

<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2.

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

**2. Change `yonk-queue.yml`** (`yonk queue init` does this): add the permissions
`actions: write` and `checks: read`, and name the workflow in the `run` job. The
`entry` job and the triggers stay as they are.

```yaml
permissions:
  contents: write              # push to main and refs/yonk/queue
  pull-requests: write         # comment on PRs and remove the label
  actions: write               # start the workflow that tests a merge
  checks: read                 # see that a job ran past its time limit
env:
  YONK_APP: 'false'              # 'true': the label queues nothing; a run started for the pull request does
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
- **An outage sends nobody back.** If GitHub can't be reached, or somebody
  cancels the run, the pull requests keep their places: see
  [When CI is down](merge-queue.md#when-ci-is-down). A missing workflow, trigger
  or `actions: write` stops the `run` job with its message instead.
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

## What GitHub has to confirm

The queue is a Git ref that everyone with write access can write, and GitHub has
no rule that protects it. So an entry proves nothing: it can name a commit that
nobody labeled or reviewed. The `run` step lands an entry only if GitHub
confirms that:

- it is an open pull request into the queue's branch;
- its head is exactly the commit that is queued;
- it is not from a fork, unless you set `forks: true`;
- it has the queue's label, added by someone who can push. An app counts only if
  it is a collaborator;
- it has the approvals that the branch's rulesets require. Only reviews by people
  who can push count, and a request for changes from one of them blocks. If the
  ruleset dismisses stale approvals, only approvals of the head count;
- GitHub itself doesn't say that it still needs a review or that changes were
  requested. That covers classic branch protection, which the workflow's token
  can't read.

It asks when it builds a batch, before any code of the pull requests runs, and
again right before it pushes to main. A pull request that is not confirmed is
sent back with a reason that starts with "not confirmed:". If one changed while
the tests ran, nothing is pushed, and the batch is built again without it.

- **If GitHub can't be asked,** nothing lands and nobody is sent back: see [When
  CI is down](merge-queue.md#when-ci-is-down). If the token lacks a permission,
  the run stops with an error.
- **Some rules can't be checked:** approval by someone who did not push last, and
  approval by named reviewers. If a ruleset of the branch requires one of these,
  every pull request is sent back.
- **A code owner's approval is checked,** if a ruleset requires it: each file of
  the pull request that has owners in `CODEOWNERS` needs the approval of one of
  them, and never the author's own. The file is read from main, not from the pull
  request, so the token needs `contents: read`. When the queue can't tell, it
  sends the pull request back and says why: if only an e-mail address could
  match, if the line of `CODEOWNERS` can't be understood, if GitHub doesn't list
  all the files (it stops at 3000), or if GitHub doesn't show the token on behalf
  of which teams a review was made. This was tested against a copy of GitHub's
  answers, not yet on GitHub itself: try it on a test repository first.
- **The label and the head are not tied.** GitHub doesn't say whether a commit was
  pushed before or after the label. Someone who can push, adds a commit to a
  labeled pull request and writes the entry by hand can land it before the
  workflow takes it out. To stop that, require approvals and dismiss stale ones.
- **It can't protect against code that the job runs.** With `test-command`, the
  tests of a pull request that was confirmed run in the job that asks and pushes.
  Such code can also find the `token` input in the job, so don't give a token
  there that can do more than the job itself. Use `test-workflow` to keep them
  apart.

`verify-entries: false` turns all of this off, for a queue that you fill with
`yonk queue enqueue` and no labels. **That opens the hole again:** everyone with
write access can then land any commit that passes the tests, without a pull
request, a label or a review, and with the queue's key past the protection of
main.

From version 0.0.1-beta.2. With an older one the run warns that nothing is
confirmed. Without the Action, give `yonk queue run` a command of your own that
confirms the entries: `--verify-cmd`, in [the CLI
reference](../CLI.md#yonk-queue-run).

## Permissions

| Permission | Needed to |
| --- | --- |
| `contents: write` | push the tested merge to main, save the queue in `refs/yonk/queue`, move `refs/yonk/landing` with each landing, and with `record` push the log to `refs/yonk/audit` |
| `pull-requests: write` | [confirm the queued pull requests](merge-queue.md#what-github-has-to-confirm), write the comment, remove the label from a pull request that is sent back, taken out or refused, and close one that landed with `squash` |
| `checks: read` | with `test-workflow` in a private repository, tell a job that ran past its `timeout-minutes` from a run that somebody cancelled |
| `actions: write` | start, and if needed cancel, the workflow in `test-workflow`, start the one in `after-landing`, and with `stop-after` start the queue's own again; not needed without those inputs |
| `id-token: write` | sign the reports to `report-url`, and get the token of your organization's App (next section); not needed without those |

### Protected main

The workflow's own token can't push to a main that only some may update, or that
requires pull requests. The `run` job then has to push with another key, one
that may bypass that rule:

| Your repository | Key | What is stored | If it leaks |
| --- | --- | --- | --- |
| In an organization | A GitHub App of the organization, which trusts this one workflow | Nothing | The App's token can write to this repository, main included, for at most an hour. It is revoked when the job ends. |
| Personal | A [deploy key](https://docs.github.com/en/authentication/connecting-to-github-with-ssh/managing-deploy-keys) with write access, as `ssh-key` of `actions/checkout` | The private key | It can write to this one repository, main included, until you delete the key. |
| Personal | A personal access token, as `token` of `actions/checkout` | The token | It can do all you gave it, as you, until it expires or you revoke it. A fine-grained one can be limited to this repository; a classic one reaches all of yours. |

Prefer the deploy key to a personal token. Store either as a secret of an
[environment](https://docs.github.com/en/actions/how-tos/deploy/configure-and-manage-deployments/manage-environments)
that only main can use, and name that environment in the `run` job. Any workflow
on any branch can read a secret of the repository itself. Use them with
`test-workflow`: with `test-command`, the pull requests' code runs in the job that
holds the key.

**With an organization's App.** This way is new: it is in GitHub's
[public preview](https://blog.github.com/changelog/2026-12-18-github-apps-now-trust-actions-workflows-as-credentials/)
since December 18, 2026, and may change. We have not yet tried it on a protected
main, so try it on a test repository first. With the App's Client ID, which is
not a secret:

```bash
yonk queue init --test-workflow ci.yml --app-client-id Iv23liEXAMPLE
```

<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2.

The `run` job then gets a token of the App for its own OIDC token, and checks out
and pushes with it. The command refuses to write this with a test command, whose
code could ask for that token too. In GitHub, a person has to:

1. Make a GitHub App in the organization that can be installed only on that
   account, with the repository permission **Contents: Read and write**. If pull
   requests may change workflows, also give it **Workflows: Read and write**, and
   take the `# ` off `permission-workflows` in `yonk-queue.yml`. Don't make a
   private key.
2. Install it on this repository only.
3. In the App's settings, under **Workload federation**, add a
   [policy](https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/creating-a-workload-federation-policy-for-a-github-app):
   this repository, the workflow file `.github/workflows/yonk-queue.yml`, the
   default branch, and the events `pull_request_target`, `push` and
   `workflow_dispatch`. If the queue lands on another branch than the default one,
   add a second policy for that branch and `push`.
4. Set up the rulesets below, with the App as bypass actor of the first.

Know this before you use it:

- **The token lasts one hour,** counted from the start of the `run` job. So the
  workflow has `stop-after: 3000`: after 50 minutes the queue starts no new batch.
  The batch that is being tested then goes on if the last full test took no longer
  than the 10 minutes that are left, or if there was none in this run. Else its
  tests are stopped. Nobody is sent back for that, and every pull request keeps
  its place. If some are left that could go on, the workflow starts itself again.
- **It doesn't start itself again** when the queue is paused, CI is down, main is
  broken for all that wait, or the run failed. Nor if it stopped for the time
  before it finished one batch: the next run would only repeat that, so this one
  fails and says so. Make the tests faster then. A single test that takes longer
  than the hour still can't land: the push fails, and main stays as it is.
- **Who can change `yonk-queue.yml` on the trusted branch can act as the App.**
  Require a review for changes to it.
- **The App's pushes start `push` workflows.** Limit those of your CI to main, and
  leave out `after-landing` (see the next section).

**Use two rulesets for main,** whichever key you take. A bypass counts for a whole
ruleset, so one ruleset with everything would free the key from all of it:

| Ruleset | Rules | Who bypasses it |
| --- | --- | --- |
| 1. Who may update main | Restrict updates | Only the queue's key: the App, with the mode **Exempt**, or deploy keys |
| 2. What a change needs | Require a pull request with reviews, require status checks | Nobody |

People stay bound by both: they can't push to main or merge past the queue, and
their pull requests need the reviews and checks.

The queue pushes the commit that it tested, and doesn't merge through the pull
request. GitHub can refuse that push because of the second ruleset, for example
when it dismisses approvals after new commits. Then nothing lands, and the log of
the `run` job has GitHub's reason. Take out the rule that it names before you let
the key bypass the second ruleset: with that bypass, only the queue still looks at the
reviews that the ruleset requires (see [What GitHub has to
confirm](merge-queue.md#what-github-has-to-confirm)), and nothing looks at its
required status checks.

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
in its first step; keep that step. The `run` step also sends back a pull request
from a fork before any of its code runs, unless you set `forks: true` or turn
`verify-entries` off: leave both as they are.

To land a contribution from a fork, a maintainer reads the whole change, pushes
those commits to a branch in your own repository, and opens a pull request from
that branch. Test forks in a separate `pull_request` workflow, where GitHub
gives them a read-only token.

## The comment on a pull request

Each pull request gets one comment, which the queue updates in place:

| State | The comment says |
| --- | --- |
| Queued | "In the merge queue. This comment changes when the pull request lands or is sent back." |
| Waiting for an approval | "In the merge queue, waiting for a person's approval.", with the rule and what is missing (see [Rules that ask for a review](merge-queue.md#rules-that-ask-for-a-review)). It goes on once a person approves. |
| Waiting for CI | "In the merge queue, waiting: CI could not be reached since", and the time (see [When CI is down](merge-queue.md#when-ci-is-down)). It is not the fault of the pull request, which keeps its place and its label; nobody has to approve anything. |
| Paused | "In the merge queue, which is paused.", with who paused it and why (see [Pause for a release or an incident](merge-queue.md#pause-for-a-release-or-an-incident)). It keeps its place. |
| Landed | "Landed on `main` by the merge queue as", and the commit. |
| Sent back | "Sent back by the merge queue.", what to do next, and why: the failing tests and the end of their log, or the function and the pull request it conflicts with. |
| Taken out | "Taken out of the merge queue:", and why: it got new commits, or its base branch changed. |
| Not queued | "Not queued:", and the two branches: the pull request targets another branch than the queue's. |
| Trial | "Trial: this would have landed", "Trial: this would have been sent back", "Trial: this would wait for a person's approval" or, if main itself fails, "Trial: this would have waited in the queue", and why. Only with `watch-only`; the pull request stays open, labeled and queued. |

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

From version 0.0.1-beta.2, `yonk queue stats` names the flaky tests of the period: each test that failed
and then passed on the same commit, how often, for which pull requests and when
last, and how long those first runs took. The text shows the ten most frequent,
`--json` all of them. The names are those the failed run's report could read
from its output; a failure without any counts as `test names unknown`, and so do
landings saved by an older yonk. A flaky test's failure is still a failure: none
is set aside.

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
> those commits existed. Only a ruleset that requires approvals and dismisses
> stale ones stops that: the repair is then sent back.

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
- A pull request that a `review` rule matches waits until a person has approved
  it on GitHub: see the next section.
- Every pull request is an agent's unless it was queued with `yonk queue enqueue
  --actor human`. The queue takes that word: whoever can push can write the
  queue. The workflow above queues everything as an agent's.
- A policy that can't be read, such as invalid JSON, stops the run with an error
  and nothing lands. Protect `.yonk/`, and repair a broken policy by pushing to
  main directly.
- The `queue` step of `yonk ci run` obeys the same rules, for its own change and
  for every pull request queued before it. It can't read reviews, so it sends
  back a pull request that a `review` rule matches.

### Rules that ask for a review

With the effect `review`, a rule asks for a person instead of refusing. The
Action then reads the pull request's reviews from GitHub:

```json
{ "rules": [
  { "name": "auth-review", "effect": "review",
    "paths": ["src/auth/"], "message": "ask the security team" }
] }
```

An approval counts only if it

- is on the exact commit that is queued. A new commit needs a new approval, and
  the label again;
- was not dismissed, and the same person asked for no changes after it;
- comes from a person's account, not from a bot or an app;
- comes from someone who can push to the repository;
- is not from the one who opened the pull request. Only that person is excluded:
  an approval counts even if the approver has pushed commits to the pull request.

One approval that counts is enough for all `review` rules. A `deny` rule still
refuses.

Until then the pull request keeps its place and its label, and the queue goes
past it, also with pull requests that change the same code. Its comment and
`yonk queue status --pr N` name the rule and what is missing. If the reviews
can't be read, it waits.

**After the approval, start the queue again.** The Action reads the reviews when
`run` starts. An approval or a dismissal during a run counts from the next run
on. So approve first and then add the label, or start the workflow by hand:

```bash
gh workflow run yonk-queue.yml
```

To have GitHub do that after each approval, add this second workflow as
`.github/workflows/yonk-queue-approved.yml` on your default branch:

```yaml
name: Yonk queue after an approval
on:
  pull_request_review:
    types: [submitted]
permissions:
  actions: write               # start the queue's workflow
jobs:
  start:
    if: github.event.review.state == 'approved' && contains(github.event.pull_request.labels.*.name, 'queue')
    runs-on: ubuntu-latest
    steps:
      - run: gh workflow run yonk-queue.yml --repo "$GITHUB_REPOSITORY"
        env:
          GH_TOKEN: ${{ github.token }}
```

Without the Action, `yonk queue run` can't see approvals, so a `review` rule
sends the pull request back.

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

## When CI is down

An outage is not a failed test. A test command, or a quick check, says so with
its exit code:

| Exit code | What the queue does |
| --- | --- |
| 0 | The tests passed. |
| 75 | The command could not test. Nobody is sent back, no batch is split and no retry is used up. |
| 78 | The command is set up wrong. The run stops at once with an error, and nobody is sent back. |
| any other | The tests failed. |

The same goes for GitHub when it can't [confirm the queued pull
requests](merge-queue.md#what-github-has-to-confirm): that counts as a 75.

After a 75 the run waits 30 seconds and tests the same batch again, then waits 60
seconds and tries a third time. If that can't test either, the run ends with
exit code 4 and says what could not be reached. Meanwhile
`yonk queue status --remote origin` starts with "waiting: CI could not be
reached since" and the time, and `yonk queue stats` counts these tries apart from
the pull requests that were sent back.
A pull request that also waits for a person's approval says only that, here with
`--pr` and in its comment, because CI is not what it waits for.

The next run starts the same batch again. It starts when somebody queues a pull
request or pushes to main, or by hand:

```bash
gh workflow run yonk-queue.yml
```

With `test-workflow` you have nothing to do: the queue gets 75 when GitHub does
not take the branch or start the workflow, when the run can't be read five times
in a row, when the run ends as `startup_failure`, and when somebody cancels it.
Two cases count as failed tests, because the pull request can be the reason, and
it would hold up the queue for good:

- The run doesn't start, and the pull request changes a file in
  `.github/workflows/`.
- GitHub cancelled the run because a job ran past its `timeout-minutes`. In a
  private repository the token needs `checks: read` to see that: without it, such
  a pull request holds up the queue. Or set `test-timeout` to less than that limit.

In your own test command, use 75 only for what no pull request can cause, such
as a registry that doesn't answer (`curl ... || exit 75`): a pull request that
always ends with 75 holds up the queue until somebody takes it out.

For a first wait other than 30 seconds, set `YONK_QUEUE_OUTAGE_WAIT` to a number
of seconds. The second wait is twice as long, and none is over 10 minutes.

## Pause for a release or an incident

From version 0.0.1-beta.2. In a release freeze, or while production is broken,
stop the queue and say why:

```bash
yonk queue pause --remote origin --reason "release 4.2"
yonk queue resume --remote origin
gh workflow run yonk-queue.yml      # after the resume: land what waited
```
<!-- needs 0.0.1-beta.2 -->

While the queue is paused, pull requests can join and leave it and keep their
order, but no batch starts and nothing lands. `yonk queue run` ends at once with
exit code 0. It, `yonk queue status`, `yonk queue wait` and the comments on the
pull requests say who paused the queue and why.
The `queue` step of `yonk ci run` tests and lands nothing either. If the steps
before it pass, the run says the same and ends with exit code 0, and `--json`
has `"passed": false`. The change is not left in the queue: run it again after
the resume.

- **A batch that is being tested** may finish its test. If it fails, that counts
  as usual. If it passes, it does not land: it is tested again after the resume.
  With `parallel`, that holds for the batch that lands next; the runs of the
  later batches are cancelled.
- **Once the command has returned, nothing lands**, not even a batch that was
  about to be pushed. For that, each landing and each pause also move the ref
  `refs/yonk/landing`, in one `git push --atomic` with main. On a server
  without atomic pushes, a landing that is being pushed at that moment can still
  go through.
- **`--drain`** still lands the pull requests that are queued now, at their
  commits of now. Those that join later wait.
- **Every workflow and terminal needs this version.** An older one stops with
  "unsupported queue state version 3" and lands nothing, but can't add or
  remove pull requests either. One that was already testing a batch when you
  paused doesn't know of the pause, and can land that batch.

To pause from GitHub's page, add this as `.github/workflows/yonk-queue-pause.yml`
on your default branch. Then open **Actions**, **Pause the queue**, **Run
workflow**. It also updates the comments, and starts the queue after a resume:

```yaml
name: Pause the queue
on:
  workflow_dispatch:
    inputs:
      do:
        description: "pause: nothing lands. drain: only what is queued now lands."
        type: choice
        options: [pause, drain, resume]
      reason:
        description: Why (needed for pause and drain)
permissions:
  contents: write              # save the pause in refs/yonk/queue
  pull-requests: write         # say it on the queued pull requests
  actions: write               # start the queue after a resume
jobs:
  switch:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: kaiserarg/yonk/action/queue@main
        with:
          version: 0.0.1-beta.2  # or newer, here and in yonk-queue.yml
          command: ${{ inputs.do == 'resume' && 'resume' || 'pause' }}
          drain: ${{ inputs.do == 'drain' }}
          reason: ${{ inputs.reason }}
      - if: inputs.do != 'pause'
        env:
          GH_TOKEN: ${{ github.token }}
        run: gh workflow run yonk-queue.yml --repo "$GITHUB_REPOSITORY"
```

Whoever can start workflows in the repository can pause the queue this way.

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
  `actions: write` and `checks: read`.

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
| `result` | `landed`; `split` (the batch failed and is tried in halves); `ejected` (the pull request is sent back); `held` (it keeps its place because main is broken); `moved` (main moved, so the batch is built again); or `error` (the run failed during the batch, or could not test it) |
| `pull_requests` | each pull request's `number`, and its `head`, the commit of it that was in the batch |
| `started_at`, `finished_at` | when the queue started and finished with the batch, in Unix seconds |

Commit ids are written in full.

**In a trial** (`watch-only`, or `--watch-only`), the queue reports what would
have become of each batch, in the same form: `landed` means that it would have
landed. `base` and `candidate` can then be commits that exist only in that run.
These fields are added, and are never in the report of a real batch:

| Field | Value |
| --- | --- |
| `watch_only` | `true` |
| `reason` | why the pull request would be sent back: `conflict`, `check` (a finding of `strict-check`) or `tests` (the test or the quick command failed or took too long). Only with `ejected`, and left out if it is none of these, such as a rule of your policy |
| `clashes_with` | the numbers of the pull requests that it clashes with, such as `[7]`; left out if none is known |

If the server answers a trial's report with HTTP 409, it has no trial of this
repository that is running. The run says so in one line, sends it nothing more
and goes on; that is no warning.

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
the run or changes what lands, and the report is not sent again.

## Check past landings again

After a fix for a wrong merge, ask whether main holds another one:

```bash
git fetch origin main
yonk queue recheck --remote origin --since "3 months ago"
```

<!-- needs 0.0.1-beta.2 -->
From version 0.0.1-beta.2.

It walks the first parents of main and merges each of the queue's landings
again with the yonk you run: the same two commits, compared with the tree that
landed. It changes no ref, worktree or index. Without `--remote` it reads your
local `main`.

Each landing is one of:

- the same;
- now a conflict;
- another clean text now;
- can't say, with the reason: a squash landing whose head is gone, a shallow
  clone, or several merge bases. This is never counted as the same.

It also lists the files where Git's line merge is clean and what landed is
another text. What differs comes first, with the pull request, the file, the
function and the `git diff` command that shows it. A text that differs is not
always wrong: a later yonk may merge better, or someone changed the merge by
hand. Only the merged text is compared: the tests, the policy and the `strict`
check are not run again.

`--since` takes a commit or a date (`YYYY-MM-DD`, or such as `2 weeks ago`).
`--only-version <text>` keeps the landings whose `Yonk-Version` line holds the
text; those without the line are counted and left out. `--json` prints one
line, [described here](../../schemas/queue-recheck.schema.json). The exit code
is 0 if nothing differs, 1 if something does, and 2 on an error. Squash
landings need their heads:
`git fetch origin '+refs/pull/*/head:refs/pull/*/head'` may bring them.

## Keep a record of every landing

The queue can write one entry to an audit log for each pull request that lands
or is sent back. It is off by default. With the Action, add `record: true` under
the `with:` of the `run` step; any value but `true` and `false` stops the run. The
summary of the step then says how many entries the run wrote, and the command
that reads them. With `watch-only` nothing is recorded.

It is on or off for the whole queue: **it can't be turned off for one pull
request**, by its author or by whoever queues it. And **anyone who can read the
repository can read the log**, in a public one everybody, logins included.

In a terminal:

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
  queue takes that word. The Action gives the login that added the label. In a
  run started for one pull request (`workflow_dispatch`), that is the login that
  started it. A pull request that `fix-command` repaired was queued again by the
  queue itself, so its entry has no login.
- its number, its branch and the target. The branch of a fork, or one that has
  moved on, is written as `refs/pull/7/head`.
- the commit it became on the target, or its own head if it was sent back.
- the files it changed.
- each check, with its result and time: `tests`, `quick check` (`--quick-cmd`)
  and `yonk check` (`--strict-check`). A retry is an entry of its own. In a
  batch, the tests ran on all its pull requests together.
- the rules of `.yonk/policy.json` that applied to it, `allow` rules included.
- `landed`, or `rejected` with the reason.
- the version of Yonk that ran the queue.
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
error. If the remote doesn't take the log, such as for a ruleset or a key that may
only read, nothing lands, every pull request that would have landed keeps its
place, and the Action's error says which right the key lacks. Without `--remote`,
the log is `yonk/audit.jsonl` in the repository's Git directory.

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

If its tests have already started, they run to the end. Then the `run` step asks
GitHub once more: without the label, closed, or with another head, the pull
request doesn't land. In the second in which the queue pushes, it is too late.

With `verify-entries: false`, or if you only ran the command above and left the
label on, a pull request whose tests have started still lands when they pass.
What lands is the commit that was queued, without later ones. With `parallel`,
that holds for the batch that lands next; the run of a later batch with that pull
request is cancelled.

## Agents: queue, wait, fix

An agent that has pushed its branch and opened pull request 12 from it can land
it without a person. It needs push access, and `gh` signed in. The label takes a
moment to queue the pull request, so tell `yonk queue wait` how long to wait for
it to join (`--join-timeout`, from version 0.0.1-beta.2):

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

An agent can also queue it from the terminal, without the label. The `run` step
sends such a pull request back unless it has the input [`verify-entries:
false`](merge-queue.md#what-github-has-to-confirm):

```bash
yonk queue enqueue --remote origin --pr 12 --head HEAD
gh workflow run yonk-queue.yml
yonk queue wait --remote origin --pr 12 --timeout 3600
```

A push doesn't take a pull request without a label out: the queue would land the
old commit. Before you push to it again, run
`yonk queue dequeue --remote origin --pr 12`.

`yonk queue wait` blocks until there is an outcome, and its exit code says which:

| Exit code | Meaning | What the agent does |
| --- | --- | --- |
| 0 | Landed. It prints the commit. | Goes on to the next task. |
| 1 | Sent back, with the reason, or taken out of the queue. | Reads `yonk queue status --remote origin --pr 12`, fixes, pushes, and runs the commands again. |
| 2 | An error, such as a pull request that was never queued, or not queued within `--join-timeout`. | Reads the message. |
| 3 | `--timeout` passed; it is still queued. | Waits again, or checks whether main is broken. |

Add `--json` for a machine-readable answer. An agent that doesn't want to block
can go on working and ask later what became of everything it queued from this
clone:

```bash
yonk queue status --mine
```

You can paste this into your agent's instructions:

> When your pull request is ready, queue it with `gh pr edit <number> --add-label
> queue`, then run `yonk queue wait --remote origin --pr <number> --join-timeout
> 300 --timeout 3600`. If it exits with 1, fix what it prints, push, and do this
> again. A push to a pull request that is still queued takes it out: add the label
> again. Never queue a pull request from a fork.

Every command and flag is in [the CLI reference](../CLI.md#yonk-queue).
