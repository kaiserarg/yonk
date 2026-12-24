# Seeded bugs: failing tests missed by `yonk verify` and pytest-astgraph

Bead yonk-z9wn5.10, run 2026-12-24. 40 small bugs in each of the five repos
pytest-astgraph reports on, the same bugs for both tools. *Missed* is a test
that fails because of the bug and that the tool would not have run.

<!-- table:begin -->
| Repo (commit) | Bugs | Failing tests | Yonk: caught | missed | test time skipped | pytest-astgraph: caught | missed | test time skipped |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| boltons (`d31d821d56`) | 40 | 231 | 231 | 0 | 92.8% | 231 | 0 | 93.0% |
| rich (`7d1483398f`) | 40 | 1,181 | 1,181 | 0 | 16.8% | 1,181 | 0 | 32.5% |
| starlette (`a82d635405`) | 40 | 1,359 | 1,359 | 0 | 50.6% | 1,359 | 0 | 45.9% |
| click (`656c391b60`) | 40 | 5,392 | 5,392 | 0 | 8.8% | 5,392 | 0 | 11.5% |
| werkzeug (`48d43973bb`) | 40 | 708 | 708 | 0 | 29.9% | 706 | 2 | 73.1% |
| **Total** | 200 | 8,871 | 8,871 | 0 | 38.4% | 8,869 | 2 | 51.8% |
<!-- table:end -->

Rebuild the table with
`python3 -I bench/verify/mutants.py --render bench/verify/mutants-py.json`.

Yonk missed none of 8,871 failing tests and pytest-astgraph missed 2, both in
werkzeug. pytest-astgraph skipped more test time in four of the five repos,
by far the most in werkzeug (73.1% against 29.9%); Yonk skipped more in
starlette. Yonk skips little in click (8.8%) and rich (16.8%).

## Method

- **Bugs.** One edit in non-test code: a flipped comparison, `+` for `-` or
  the reverse, a negated condition, or a changed returned constant. The order
  is fixed by the seed (0), and sites are tried in that order until 40 make a
  test fail. Repos, commits, seed and the pytest-astgraph version (0.1.1) are
  in `mutants.toml`, committed before the first run.
- **The selections were not run.** The full suite runs once per bug to learn
  which tests fail, and those are compared with what each tool selects. *Test
  time skipped* comes from the per-test durations of one clean run: seconds of
  the tests left out over all seconds, pooled over the repo's bugs. The time a
  tool takes to select, and pytest's startup and collection, are not counted.
- **Unstable tests are left out, for both tools alike.** Before any bug is
  seeded the clean suite runs 3 times alone and 20 times at the load bugs are
  tried at (3 clones on 4 cores). A test that fails in any of these is left out
  of the whole repo. A test that fails with a bug is also rerun once on the
  clean tree and left out if it fails there.
- A file that no longer collects counts as one failing test.
- Every repo's result has its Python version, installed packages, and each bug
  with file, line, before, after and missed tests in `mutants-py.json`.

### Tests left out

- rich: `tests/test_console.py::test_brokenpipeerror`, which failed in 3 of the
  20 clean runs (see "A rule added after the first run").
- starlette: `tests/test_staticfiles.py::test_staticfiles_with_invalid_dir_permissions_returns_401`,
  both variants, which failed in all 20. It expects a permission error, and the
  benchmark ran as root.
- boltons, click, werkzeug: none.

### Bugs tried

| Repo | Tried | Used | No test failed | Hung (killed) |
|---|---:|---:|---:|---:|
| boltons | 52 | 40 | 11 | 1 |
| rich | 46 | 40 | 5 | 1 |
| starlette | 46 | 40 | 3 | 3 |
| click | 46 | 40 | 6 | 0 |
| werkzeug | 48 | 40 | 8 | 0 |

## Every miss and its cause

Yonk: none.

pytest-astgraph: two. Both were reproduced by hand on the werkzeug commit.

- `werkzeug-06`, `src/werkzeug/wsgi.py:650`, `==` to `!=` in the module's
  `__getattr__`. Missed `tests/test_security.py::test_safe_join_os_sep`.
  The bug makes any attribute lookup that falls through to `__getattr__` raise
  a deprecation warning, which werkzeug's settings turn into an error. Python
  looks up `__path__` that way during `from ..wsgi import ...`, so
  `import werkzeug` itself fails. This test imports `werkzeug.security` inside
  its body and never uses `wsgi`. It fails only because the package's
  `__init__` imports `wsgi` indirectly, a link pytest-astgraph's
  documentation says it leaves out on purpose. The other 23 failures are test
  files that no longer collect. Yonk ran the full suite here, with the reason
  "changed code reaches no test".
- `werkzeug-24`, `src/werkzeug/debug/__init__.py:308`, negated condition in
  `DebuggedApplication.pin`. Missed `tests/test_debug.py::test_basic[True]`.
  The test starts `tests/live_apps/run.py` in a new Python process with the
  debugger on, and the bug breaks the debugger there. No import or fixture
  links the test to `werkzeug.debug`, and pytest-astgraph's documentation names
  code run in a subprocess as a case it misses. It did select other tests in
  the same file. Yonk caught this one because it picks whole files and
  `test_debug.py` imports `werkzeug.debug`, not because it follows the
  subprocess.

## A rule added after the first run

The first run had only the single clean rerun. It gave Yonk one miss
(`rich-39`, `rich/progress.py:1523`) and pytest-astgraph four (`rich-04`,
`rich-07`, `rich-21` and `rich-39`), all the same test:
`tests/test_console.py::test_brokenpipeerror`. None was caused by a bug:

- The test runs `python -m rich | head -1` and expects exit code 1 from the
  broken pipe. If rich has written everything before `head` exits, the code is
  0 and the test fails.
- Running that pipeline in a loop under load gave exit code 0 in 24 of 85 runs
  on the clean tree and in 26 of 85 with the `rich-39` bug: the same rate.
- `python -m rich` never imports `rich/progress.py`, so `rich-39` cannot
  change what the test sees.

A test that fails 30% of the time usually passes one rerun, so the 20 clean
runs above were added. The rule looks at clean runs only, not at bugs or at
either tool. rich was run again from the start with it, same seed and order.
The other four repos kept their bugs: their 20 clean runs were made afterwards,
with the same packages, and no further test failed in
them.

So the Yonk miss of the first run is not a Yonk defect, and no bead was filed
for it.

## Reading this next to pytest-astgraph's own numbers

- Its published test puts `raise RuntimeError` at the top of a random function
  and misses 7 failing tests in the same five repos. Our bugs are smaller and
  of other kinds, so the two sets of numbers are not directly comparable.
- Yonk picks test files, pytest-astgraph picks test functions. That is why it
  can skip more time where one file holds many unrelated tests.
- pytest-astgraph collects every test file before it selects. A real run
  would go red on a file that no longer collects, even where this report
  counts a miss.
- These are 40 bugs per repo in five Python libraries. No misses here does not
  mean none elsewhere.
