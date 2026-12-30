# Run only the affected tests in any CI, or on your own machine

`yonk verify` runs the tests that reach the functions a change touches.
[`verify-action`](../../verify-action/README.md) runs it in GitHub Actions.
`verify-action/verify.sh` is the same thing for everywhere else: GitLab CI,
Buildkite, or a script that merges your agents' pull requests on one machine.

It has two modes. **`learn`**, the default, runs every test and reports what the
selection would have skipped and missed. **`select`** runs only the affected
tests, and only on a pull request. Everything else runs every test: a push, the
merge queue, a sample of pull request commits (5% unless you say otherwise), and
any case in doubt, such as a base that can't be found or a shallow clone without
the merge base. The exit status is that of your tests.

It needs Linux or macOS, `git`, Python 3, a Yonk release that has
`yonk verify --learn`, and whatever your tests need. Get the script and Yonk
from outside your repository's folder, where they would count as changes:

```bash
git clone --depth 1 https://github.com/kaiserarg/yonk "$HOME/yonk-tools"
YONK_INSTALL_DIR="$HOME/yonk-tools/bin" sh "$HOME/yonk-tools/install.sh"
```

## GitLab CI

```yaml
test:
  image: python:3.13 # an image that can run your tests
  variables:
    GIT_DEPTH: 0 # the selection needs the merge base
  rules:
    - if: $CI_PIPELINE_SOURCE == "merge_request_event"
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH
  before_script:
    - pip install -r requirements.txt
    - git clone --depth 1 https://github.com/kaiserarg/yonk /tmp/yonk-tools
    - YONK_INSTALL_DIR=/tmp/yonk-tools/bin sh /tmp/yonk-tools/install.sh
  script:
    - sh /tmp/yonk-tools/verify-action/verify.sh --yonk /tmp/yonk-tools/bin/yonk --report yonk-verify-report.json
  artifacts:
    when: always
    paths: [yonk-verify-report.json]
```

The base, head, project, merge request number and event come from GitLab's own
variables. A merge train counts as the merge queue, so it runs every test. To
skip tests on merge requests, add `--mode select`, or set the CI/CD variable
`VERIFY_MODE` to `select`.

## Buildkite

Put the commands in a script, say `.buildkite/verify.sh`, and run it with a
step `command: sh .buildkite/verify.sh`. (Written in `pipeline.yml` itself,
each `$` would have to be `$$`.)

```bash
#!/bin/sh
set -eu
tools=$(mktemp -d)
git clone --depth 1 https://github.com/kaiserarg/yonk "$tools"
YONK_INSTALL_DIR="$tools/bin" sh "$tools/install.sh"
# An agent that keeps its checkout can have an old target branch.
branch=${BUILDKITE_PULL_REQUEST_BASE_BRANCH:-}
[ -z "$branch" ] || git fetch origin "+refs/heads/$branch:refs/remotes/origin/$branch"
sh "$tools/verify-action/verify.sh" --yonk "$tools/bin/yonk" --report yonk-verify-report.json
```

Upload the report with `artifact_paths: yonk-verify-report.json` on the step.
The base, head, repository, pull request number and event come from the
`BUILDKITE_*` variables. A merge queue build runs every test.

## Your own machine

No CI variables are needed, and nothing uses the network unless you name a
`--server`. To check an agent's branch before you land it:

```bash
git fetch origin
git switch --detach origin/agent-branch
sh "$HOME/yonk-tools/verify-action/verify.sh" --yonk "$HOME/yonk-tools/bin/yonk" \
  --event pull_request --mode select --base origin/main --repo acme/app --pr 7
```

A selected run is not enough to land on. Run every test on the merged result
first, as a merge queue would:

```bash
set -e
git switch --detach origin/main
git merge --no-ff --no-edit origin/agent-branch
sh "$HOME/yonk-tools/verify-action/verify.sh" --yonk "$HOME/yonk-tools/bin/yonk" \
  --event merge_group --base origin/main --repo acme/app
git push origin HEAD:main
```

Without `--event pull_request`, every run is a full one.

## Flags

A flag wins over the variable `VERIFY_<NAME>` (such as `VERIFY_BASE`), which
wins over what GitLab or Buildkite say.

| Flag | Meaning |
| --- | --- |
| `--mode` | `learn` (default) or `select`. |
| `--sample` | With `select`, the percentage of pull request commits, 0 to 100, that still run every test. Default 5. |
| `--event` | `pull_request`, `merge_group` (the merge queue), `push` or `manual` (default). Only `pull_request` can skip tests. |
| `--base` | The commit or ref to compare with. |
| `--head` | The pull request's head commit. It must be checked out, or merged into what is. Default `HEAD`. |
| `--repo` | The repository, `owner/name`. |
| `--pr` | The pull request's number. |
| `--private` | `true` or `false`, for the report. GitLab says it; elsewhere it is left out unless you give it. |
| `--server` | Send the report to this server (https; http only for localhost). |
| `--report` | Where to write the report. Default: a new temporary file, whose path is printed. |
| `--yonk` | The `yonk` binary. Default: `yonk` in `PATH`. |

## Sending reports to a server

With `--server`, the script asks it before a run that could skip tests whether
the repository may, and sends it the report afterwards; see
[the Action's README](../../verify-action/README.md#keeping-reports-in-one-place)
for both requests. The server can hold a repository in learn mode, and can't
turn `select` on. No answer means learn, and a failed upload only warns.

The token comes from the variable `VERIFY_TOKEN` and from nowhere else: a flag
would show in the list of processes.

- **GitLab:** add a masked CI/CD variable named `VERIFY_TOKEN`.
- **Buildkite:** in the script,
  `export VERIFY_TOKEN="$(buildkite-agent secret get VERIFY_TOKEN)"`.

The script never prints it and doesn't pass `VERIFY_*` variables to your tests.
The tests still run on the same machine as the same user, so don't give the
token to a job that runs code you don't trust. Pull requests from forks are
never asked about or sent, and run every test.

A server takes a repository name of the form `owner/name`. In a GitLab
subgroup, give one with `--repo`.

## What a report contains

No source code, no test output and no environment variables. It does have file
paths and test names. The file has the fields from `schema` on; the server also
gets the six before it.

| Field | Content |
| --- | --- |
| `repo` | The repository, `owner/name`. |
| `pr` | The pull request's number, if known. |
| `commit` | The pull request's head commit, or else the commit that was tested. |
| `event` | The event, such as `pull_request` or `push`. |
| `private` | Whether the repository is private. Left out if unknown. |
| `tests_skipped` | `true` only if the run really left tests out. |
| `schema` | Always `yonk/verify-learn`. |
| `schema_version` | The version of these fields. |
| `base` | The commit the change was compared with. |
| `head` | The commit that was checked out. |
| `mode` | What the selection picked: `selected` tests, the `full` suite, or `none`. Not the script's mode. |
| `reason` | Why it picked every test or none, or null. It can name changed files. |
| `selected` | How many test files the selection has. |
| `total_tests` | How many test files there are. |
| `selected_seconds` | Time of the selected tests. |
| `skipped_seconds` | Time of the tests the selection would have left out. |
| `unattributed_seconds` | Time of tests that could not be told apart as selected or skipped. |
| `rerun_seconds` | Time of whole suites that ran again because a part of them failed. |
| `yonk_seconds` | Yonk's own time. |
| `saved_seconds` | `skipped_seconds` minus `yonk_seconds`, or 0 if that is negative. |
| `slower_seconds` | `yonk_seconds` minus `skipped_seconds`, or 0 if that is negative. |
| `missed` | Failures the selection would have missed: the test's id, the runner, and the directory. |
| `flaky` | The same, for tests already known to be flaky. |

After a `select` run that left tests out, nothing is known about those: their
times are 0 and `missed` is empty, which is not evidence that nothing was
missed. Only learn runs show that. When there is no commit to compare with,
every test runs and there is no report.
