# Yonk check: semantic merge checks for pull requests

Git merges line by line, so a pull request can merge cleanly and still break
the build: one branch renames a function, another adds a call to the old name,
and neither diff shows a conflict. This Action merges the pull request onto
its base in memory, function by function, the way the
[Yonk](https://github.com/kaiserarg/yonk) merge driver does, and reports what
a line merge misses as warning annotations on the PR's diff:

- **broken references**: one side renamed or deleted a symbol, or the import
  that bound it, and the merged code still uses it;
- **duplicate definitions**: both sides added a definition with the same name
  and different bodies, and the merged file keeps both;
- **both-edited definitions**: both sides edited one function differently.
  The merge may be clean, but nobody has reviewed the combined code.

If the PR does not merge cleanly onto its base, each conflicted file gets a
notice annotation, and the **conflict forecast** runs Yonk's merge driver on
every file Git leaves in conflict. When Yonk resolves at least one of them,
the Action posts one comment on the PR ("Yonk would merge this conflict
cleanly", or how many of the conflicted files it would resolve) with a
one-line install. Later pushes update that comment in place, so a PR never
gets more than one. Set `conflict-comment: false` to keep the forecast in the
job log only.

Findings never fail the job unless you set `strict: true`. The checks run on
TypeScript, JavaScript, Python and Go; other files are merged line by line and
not checked.

## Usage

Add `.github/workflows/yonk-check.yml` to your repository:

```yaml
name: Yonk check

on:
  pull_request:

permissions:
  contents: read
  pull-requests: write # for the conflict-forecast comment

jobs:
  check:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0 # the check needs the merge base
      - uses: kaiserarg/yonk/action@main
```

That is all: on a `pull_request` event the Action compares the PR's head with
its base, installs Yonk `0.0.1-beta.1`, and annotates the diff.
Without `pull-requests: write` (and on pull requests from forks, whose token
is read-only) the forecast cannot comment: it prints a warning and the job
still passes.

To turn the forecast comment off:

```yaml
      - uses: kaiserarg/yonk/action@main
        with:
          conflict-comment: false
```

To fail the check on any finding, and to pin the Yonk version:

```yaml
      - uses: kaiserarg/yonk/action@main
        with:
          version: 0.0.1-beta.1
          strict: true
```

To use the count in a later step:

```yaml
      - uses: kaiserarg/yonk/action@main
        id: yonk
      - run: echo "Yonk found ${{ steps.yonk.outputs.findings }} finding(s)"
```

## Inputs

| Input | Default | Description |
| --- | --- | --- |
| `base` | the PR's base commit | Base commit or ref to merge onto. Set it (with `head`) to run outside a `pull_request` event. |
| `head` | the PR's head commit | Head commit or ref to merge. |
| `version` | `0.0.1-beta.1` | Yonk release to install, or `latest` (the newest stable release; betas are skipped). |
| `yonk-path` | empty | Use this `yonk` binary instead of installing a release, e.g. one built earlier in the workflow. |
| `strict` | `false` | Fail the step when there are findings, including both-edited definitions. |
| `working-directory` | `.` | The repository to check. |
| `conflict-comment` | `true` | On a PR that conflicts with its base, post (or update in place) one comment saying whether Yonk would merge the conflict. `false` prints the forecast to the job log only. |
| `github-token` | `${{ github.token }}` | Token for the forecast comment. It needs `pull-requests: write`. |

## Outputs

| Output | Description |
| --- | --- |
| `findings` | Number of findings (warning annotations) the check reported. |

## How it works

1. Installs `yonk` from a GitHub Release with
   [`install.sh`](../install.sh), or uses `yonk-path`.
2. Fetches the base and head commits if the checkout lacks them (a shallow
   clone is unshallowed, so `fetch-depth: 0` is optional but saves a fetch).
3. Runs `yonk check --base <base> --head <head> --format github`, which prints
   one workflow annotation per finding.
4. Runs the conflict forecast,
   [`forecast.py`](../integrations/github-action/forecast.py) (Python 3,
   standard library): `git merge-tree` finds the files Git leaves in
   conflict, and `yonk merge` runs on each of them. A file counts as resolved
   only when Yonk merges it cleanly, so the comment never overclaims. No
   comment is created unless Yonk resolves at least one file, and an existing
   one is always updated.

The check step fails only if `yonk check` itself errors (for example, no base
or head: run it on `pull_request`, or set both inputs), or if `strict` is on
and there are findings. The forecast never fails the job: problems such as a
read-only token become warnings.

The checks compare identifiers by name. They are a heuristic, not a type
checker: uses through strings or reflection are invisible, and a reused name
can produce a false alarm. See
[How Yonk works](../docs/HOW_IT_WORKS.md#9-semantic-checks-across-files) for
details.

## Run it locally

The same check runs on your machine before you push:

```bash
yonk check --base origin/main --head HEAD
```

Exit code 0 means no break was found, 2 means a finding, 1 an error. See the
[main README](../README.md) to install Yonk and set it up as Git's merge
driver, so these conflicts are resolved entity by entity when you merge.
