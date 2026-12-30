# Yonk verify: run the tests a pull request affects

`yonk verify` follows the calls and imports from the functions a change touches
to the tests that reach them. This Action runs it in CI, in one of two modes:

- **`learn`** (the default) runs **every** test, and reports what the selection
  would have skipped, how long that took, and any failure it would have missed.
- **`select`** runs only the affected tests on most pull requests, and still
  runs every test before or on your main branch.

Start with `learn`. It skips nothing, so it is safe to add today, and its
reports tell you whether `select` is worth it for your repository.

## Usage

Add `.github/workflows/yonk-verify.yml`, with the setup your tests need:

```yaml
name: Tests

on:
  pull_request:
  push:
    branches: [main]
  merge_group:

permissions:
  contents: read

jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0 # the selection needs the merge base
      - uses: actions/setup-node@v4
        with:
          node-version: 22
      - run: npm ci
      - uses: kaiserarg/yonk/verify-action@main
```

The step replaces the one that runs your tests: it fails when they fail. It
runs them with Vitest, Jest, Bun, pytest, `go test`, `cargo test`, Maven or
Gradle, whichever each test file belongs to. In learn mode, the result is also
in the job's summary.

It needs Linux or macOS, Python 3, and a Yonk release that has
`yonk verify --learn`. Files that earlier steps create and Git doesn't ignore
count as changes, and usually make Yonk select every test.

## What each mode does

| Event | `mode: learn` | `mode: select` |
| --- | --- | --- |
| Pull request | every test | the affected tests |
| Pull request commit in the sample | every test | every test, in learn mode |
| Merge queue (`merge_group`) | every test | every test, in learn mode |
| Push, and any other event | every test | every test, in learn mode |

To turn `select` on:

```yaml
      - uses: kaiserarg/yonk/verify-action@main
        with:
          mode: select
          sample: 5
```

- **The full run before main** is the one in the merge queue. If you don't use a
  merge queue, the full run is the one on the push to main, so it comes *after*
  the merge: a missed failure then shows up on main.
- **The sample** is chosen from a hash of the pull request's head commit, so a
  rerun decides the same way. A sampled run reports any failure the selection
  would have missed.
- **When in doubt, it learns.** An invalid input, a server that doesn't answer,
  or a selection that can't be computed all mean that every test runs. And
  `yonk verify` itself selects every test when it can't follow a change, such
  as one to a lockfile. With no commit to compare with, as in a shallow clone
  without the merge base, every test runs and there is no report.

### When not to turn `select` on

- **The saving is small.** Compare `saved_seconds` in the reports with the time
  of the whole job. Skipping a minute of tests is not worth the risk.
- **Any report had a missed failure.** One entry in `missed` means that the
  selection doesn't see everything your tests depend on. Stay in `learn`, and
  please [open an issue](https://github.com/kaiserarg/yonk/issues).
- **You have only a few reports.** Runs in which nothing failed say little
  about what would have been missed.

## Inputs

| Input | Default | Description |
| --- | --- | --- |
| `mode` | `learn` | `learn` or `select`, see above. |
| `sample` | `5` | With `mode: select`, the percentage of pull request commits, 0 to 100, that still run every test. |
| `server` | empty | Send each report to this server, see below. Without it, nothing leaves the runner. |
| `token` | empty | Bearer token for `server`. Pass it from `secrets`. |
| `version` | `0.0.1-beta.1` | Yonk release to install, or `latest` (the newest stable release; betas are skipped). |
| `yonk-path` | empty | Use this `yonk` binary instead of installing a release. |
| `working-directory` | `.` | The repository to test. |

## Outputs

| Output | Description |
| --- | --- |
| `mode` | The mode that ran, `learn` or `select`. |
| `tests-skipped` | `true` if the run left tests out, else `false`. |

## Keeping reports in one place

Without `server`, this Action sends nothing anywhere. A team that wants its
reports in one place can name a server of its choice:

```yaml
      - uses: kaiserarg/yonk/verify-action@main
        with:
          mode: select
          server: https://ci-reports.example.com
          token: ${{ secrets.YONK_CI_TOKEN }}
```

- **Before the run**, if it could skip tests:
  `GET <server>/api/v1/ci/mode?repo=<owner/name>`, answered with
  `{"mode": "learn"}` or `{"mode": "select"}`. The stricter of that and `mode`
  wins, so the server can hold a repository in learn mode but can't turn
  `select` on. An error, any other answer, or none within 5 seconds means
  `learn`.
- **After the run**, passed or failed: `POST <server>/api/v1/ci/reports` with
  the report below as JSON. A failed upload is a warning and never fails the
  job.

The URL must be `https` (`http` only for localhost), and redirects are not
followed. The token goes in the `Authorization` header, is masked in the log,
and is not given to the step that runs your tests. Always pass it from
`secrets`: GitHub prints the inputs of a step before the Action can mask them.

Pull requests from forks get no secrets, so nothing is sent for them. With a
`server`, they always run every test.

Use the Action in one job per commit. With several (a matrix, say), a server
may keep only the last report of a commit.

### What a report contains

No source code, no test output and no environment variables. It does have file
paths and test names. These are all its fields:

| Field | Content |
| --- | --- |
| `repo` | The repository, `owner/name`. |
| `pr` | The pull request's number. Left out for other events. |
| `commit` | The pull request's head commit, or else the commit that was tested. |
| `event` | The event, such as `pull_request` or `push`. |
| `private` | `true` or `false`: whether the repository is private. Left out if the event doesn't say. |
| `tests_skipped` | `true` only if the run really left tests out. `false` in learn mode, so for sampled runs too. |
| `schema` | Always `yonk/verify-learn`. |
| `schema_version` | The version of these fields. |
| `base` | The commit the change was compared with. |
| `head` | The commit that was checked out. |
| `mode` | What the selection picked: `selected` tests, the `full` suite, or `none`. Not the Action's mode. |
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
| `missed` | Failures the selection would have missed: the test's id (its path or Go package), the runner, and the directory. |
| `flaky` | The same, for tests already known to be flaky. |

In `select` mode the tests left out did not run, so nothing is known about them:
`skipped_seconds`, `unattributed_seconds`, `rerun_seconds` and `saved_seconds`
are 0, `slower_seconds` equals `yonk_seconds`, and `missed` and `flaky` are
empty. That is not evidence that nothing was missed; only learn runs show that.

## Outside GitHub Actions

`verify.sh` gives the same modes, report and upload in GitLab CI, Buildkite or a
script of your own: see
[the guide](../docs/guides/verify-any-ci.md).

## Run it locally

```bash
yonk verify --base origin/main --list   # the affected tests; runs nothing
yonk verify --base origin/main          # run them
yonk verify --base origin/main --learn  # run every test, and compare
```

## Tests

```bash
python3 -m unittest discover -s verify-action
```
