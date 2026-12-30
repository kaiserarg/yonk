# Run only the affected tests

`yonk verify` compares your change with a base branch, follows imports and calls
from what changed to the tests, and runs only those. A test it wrongly leaves
out is a bug you may not see until later, so don't take its word for it. Go in
this order:

1. [Replay past changes](#replay-past-changes). Runs no test.
2. [Learn mode](#learn-mode) in CI. Runs every test and compares.
3. [Select mode](#select-mode), with a full run before main.

[`affected-tests.sh`](affected-tests.sh) runs the commands below on a small Go
repository that it creates. Run it from a clone of Yonk with
`bash docs/guides/affected-tests.sh`; it needs `git`, `go` and `yonk`.

You need a [Yonk install](../../README.md#install). If `yonk verify --help` does
not list `--history`, build the newest code as that section shows.

## Replay past changes

In your repository:

```bash
yonk verify --history 50
```

For each of the last commits on your branch, this counts the test files Yonk
would have selected, with the commit's first parent as the base. It runs no test
and sends nothing anywhere. It works in a temporary worktree, so yours is not
touched.

Read three things:

- **The median share selected.** The closer to all of the tests, the less there
  is to gain.
- **The reasons for full runs.** They name the files that make Yonk give up.
- **Counts are not time.** Add `--junit` with a JUnit XML report of a full run,
  written outside the repository, to see seconds too.

Expect that it may not be worth it. When we replayed busy public repositories,
the median change in most of them selected nearly every test file: supabase,
opentelemetry-collector-contrib, home-assistant and mlflow saved nothing for a
typical change, and vscode and next.js gave no result at all
([the table and its method](../../bench/verify/history.md)). If a large
repository takes too long, replay fewer commits.

A stronger check also runs the tests each commit would have skipped:

```bash
yonk verify --history 50 --run-skipped
```

It reports a test that fails there but passes on the parent commit, and exits
with an error. It is slow, and every commit starts from a clean checkout without
installed dependencies, so tests that need an install step are listed as not
run. Not run is not passed.

**Stop here** if the saving is small.

## Learn mode

Learn mode runs every test. It also reports what the selection would have
skipped, how long that took, and any failure it would have missed. Nothing is
skipped, so it is safe to add:

```bash
yonk verify --base origin/main --learn --report ../yonk-learn.json
```

Keep the report file outside the repository, or Git sees it as a change. The
exit status is that of your tests.

On GitHub, [the verify action](../../verify-action/README.md) does this for each
pull request. Replace the step that runs your tests, after your usual setup:

```yaml
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0 # the selection needs the merge base
      # set up your language and install your dependencies here
      - uses: kaiserarg/yonk/verify-action@main
```

Files that earlier steps create and Git doesn't ignore count as changes, and
usually make Yonk select everything.

**Stop, and stay in learn mode,** if the reports show a small saving compared
with the whole job, or any missed failure you can't explain. A missed failure
you can explain with [a limit below](#limits) is still a reason to stay, unless
you can remove the cause. Reports in which nothing failed say little about what
would be missed, so wait for some that have real failures.

## Select mode

Now let it skip on pull requests, and keep a full run before main:

```yaml
      - uses: kaiserarg/yonk/verify-action@main
        with:
          mode: select
```

The action still runs every test on pushes, in the merge queue and on a sample
of pull requests. Add `merge_group` to the workflow's triggers and use a merge
queue: without one, the full run happens on the push to main, after the merge.
See [its table of what runs when](../../verify-action/README.md#what-each-mode-does).

Locally, or in another CI system, the same choice is yours to make: run the
selection on pull requests, and your whole suite with your usual command before
main.

```bash
yonk verify --base origin/main --list
yonk verify --base origin/main
```

The first only lists the selected tests. The second runs them. Without
`--base`, Yonk uses `origin/main`, else `main`, else `master`. It compares the
merge base with your working tree, including uncommitted and untracked files.
`--json` prints the selection for a script and runs nothing.

## How a test is chosen

The demo repository has `cart`, which calls `tax`, and `greet`, which calls
neither. After a change to the function `WithTax`:

```bash
yonk verify --base origin/main --why cart/cart_test.go
```

```text
tax/tax.go:WithTax -> cart/cart.go:Total -> cart/cart_test.go:TestTotal
```

Read it from left to right: the changed function, the function that calls it,
and the test that calls that. For a test that is left out:

```bash
yonk verify --base origin/main --why greet/greet_test.go
```

```text
greet/greet_test.go: not selected
```

Yonk chooses from the source alone, not from earlier test runs. It matches by
name, and where it sees it can't be precise, it takes more: a change between
functions counts as a change to the whole file. It does not always see that; see
[Limits](#limits).

A file Yonk cannot parse (a syntax error, or syntax it does not know) is
treated as one that may use anything it names: what it imports and, in Python,
Rust and Java, every function, class and file whose name its text holds (in Go,
those of its own package and of the packages it imports). So a test reached
through such a file is still selected, at the cost of some that did not need to
run. These links are guesses, so they only ever add tests: if a change reaches
tests through them alone, the whole suite runs and the reason names the files.

### What runs everything

- A changed file that Yonk doesn't read as code: config, manifests, lockfiles,
  data, workflow files, other languages.
- A deleted or renamed file.
- A change to code that reaches no test at all. Yonk can't tell "untested" from
  "a link I missed".
- A change that reaches tests only through a file that can't be parsed.
- A change that reaches the preload file of `bun test`.

A change to documentation only (Markdown, reStructuredText, AsciiDoc) selects no
test. So can a change to build tooling that no test reaches and no other code
names, such as a `benchmarks` directory.

### What it works with

| Language | Test runners |
| --- | --- |
| TypeScript and JavaScript | Vitest, Jest, Bun |
| Python | pytest |
| Go | `go test` |
| Rust | `cargo test` |
| Java | JUnit, through Maven or Gradle |

A JavaScript repository with another runner, such as Mocha, is treated as a
Jest one: `--list` works, but Yonk can't run its tests.

## Limits

Yonk sees what the source says. In each case below it can skip a test that
fails, without a warning. We checked each on a small example. A small example can
hide the problem: if no other test reaches the changed code, everything runs.

- **Code loaded by a computed name.** `importlib.import_module("plugins." + name)`
  in Python, or `import()` of a template string in TypeScript. A test that
  imports the plugin directly is selected; one that loads it by name is not.
- **Subprocesses.** A test that starts `python -m yourtool`, or a Go test that
  calls `go run`, is not linked to the code it starts.
- **Services.** A test that calls your server over the network is not linked to
  the server's code, even in the same repository. A change to a service in
  another repository is in no diff, so nothing is selected for it.
- **pytest plugin names built at run time,** such as a `pytest_plugins` list made
  in a comprehension. Their fixtures are not followed.

What to check before select mode: search your code and tests for these patterns,
and make sure the full run before main covers them.

In seeded-bug tests on small Python libraries, Yonk missed none of the failing
tests ([results](../../bench/verify/mutants.md)). That says how it did on those
libraries, not how it will do on yours.

## Other tools

These are good tools. The descriptions come from their own documentation.

| Tool | How it chooses | Prefer it when |
| --- | --- | --- |
| [Vitest `--changed`](https://vitest.dev/guide/cli) | Tests affected by the files Git reports as changed; [some files rerun everything](https://vitest.dev/config/forcereruntriggers). Its `related` command does not follow dynamic imports such as `import(filepath)` | Your tests are all Vitest: it is built in and uses your own Vite setup |
| [Jest `--findRelatedTests`](https://jestjs.io/docs/cli) | Tests that cover the source files you pass it. `--changedSince` picks the files from Git; `--onlyChanged` notes that it needs a static dependency graph | Your tests are all Jest, for example in a pre-commit hook on staged files |
| [pytest-testmon](https://testmon.org/) | Records which code each test runs, with Coverage.py, and reruns a test when that code changes, or when it failed last time | Python that loads code dynamically, and you can keep its data file between CI jobs |
| [pytest-astgraph](https://github.com/alirezatheh/pytest-astgraph) | Reads imports and pytest fixtures, without a recorded run. Its README lists subprocesses as unreachable | Python only, and you want single test functions instead of files, or its option to run everything on a dynamic import it can't resolve |

In our seeded-bug comparison, pytest-astgraph missed slightly more failing tests
than Yonk, but skipped more test time in most of the libraries
([results](../../bench/verify/mutants.md)). In the TypeScript comparison, Vitest
`--changed` missed nothing while Yonk did
([results](../../bench/verify/mutants-ts.md)).

Yonk is worth a try when one repository mixes languages or runners, when you want
to see the chain from a change to a test, or when you want the replay and learn
reports before you skip anything.
