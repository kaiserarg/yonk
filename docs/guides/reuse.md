# Stop paying for CI runs that can't tell you anything new

Most pushes change nothing that most CI jobs look at. `yonk reuse` skips a
command when nothing it reads has changed since it last passed:

```bash
yonk reuse -- npm test
```

```text
yonk reuse: `npm test` skipped: passed 3 h ago at 4182ca4 in 3.5 min; none of the 823 paths it used has changed
```

You don't list any inputs. The first run is watched with
[`strace`](https://strace.io): every file the command opens, looks for or
lists becomes part of that pass. It works for any language and test runner.

## Set it up in GitHub Actions

Put `yonk reuse --` before the command, and keep the passes in the cache:

```yaml
      - run: sudo apt-get install -y strace && npm i -g yonk-cli
      - uses: actions/cache@v4
        with:
          path: .yonk-reuse
          key: yonk-reuse-${{ github.job }}-${{ github.run_id }}-${{ github.run_attempt }}
          restore-keys: yonk-reuse-${{ github.job }}-
      - run: yonk reuse --store .yonk-reuse -- npm test
```

In a matrix, add the matrix values to both keys. A pull request reads the
passes of its own branch and of main, and can't write to main's: that is how
GitHub's cache works.

Watching a command makes it slower: 11% for a build of 45 seconds, 28% for a test
run of 2 seconds. So it pays off for jobs that are skipped often. Those are jobs that read only part of the
repository: one package of a monorepo, a linter, the docs build. A job that
compiles or imports everything runs on almost every change, and is only skipped
when the code it reads is the same.

## Decide file by file

```bash
yonk reuse --each 'tests/**/test_*.py' -j 4 -- pytest -q {}
```

This runs the command once per matching file, and skips each file on its own.
It helps when test files use different parts of the code. When every test
imports the whole package, all of them run after any change to it.

## What makes a pass count

Everything must be the same as when it passed:

- each file it read or executed, by content, and each file it looked for and
  didn't find;
- the names in each directory it listed;
- the command, its directory and its environment. Variables that differ in every
  CI run (`GITHUB_*`, `RUNNER_*`, `CI_*` and the like) are not passed on to the
  command. `--env GITHUB_SHA` passes one on, and its value must then match.

A failure is never reused. A pass is not kept, and Yonk says why, when the
command

- connects to another machine or to a service it did not start;
- leaves files behind that a skipped run would not make, or removes some;
- changes a file it reads, or somebody else does while it runs;
- does something the trace can't follow.

Known cache and build directories (`target`, `__pycache__`, `.pytest_cache`,
`node_modules/.cache` and others) are neither inputs nor results, unless Git
tracks files in them. Add your own with `--scratch <PATH>`. Paths are relative
to the directory you run Yonk in.

The command gets an empty temporary directory of its own in `TMPDIR`.

## What it can't see

The clock, random numbers, when a file was last modified, and facts about the machine such as its number of
cores. That is why a pass expires after 7 days (`--max-age`). To check that
reuse is right for your tests, let some reusable passes run anyway:

```bash
yonk reuse --recheck 5 -- npm test
```

That runs 5% of them. If one fails, Yonk says so, forgets the command's passes
and exits with the failure. Keep the full run before a release.

Whoever can write to the store can make a command be skipped, so share it only
between jobs that trust each other.

Only Linux can watch a command. Elsewhere, and without `strace`, the command
simply runs.

## See what it saves

```bash
yonk reuse --stats
```

It shows the runs skipped, the time they would have taken, and which commands
could not be reused and why. `yonk --dry-run reuse -- npm test` says whether a
command would run, without running it.
