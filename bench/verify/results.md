| Repo (HEAD) | Cases | Broken | Caught by verify | Missed | Flaky | Full suite (s) | `yonk verify` (s) | Time saved | Speedup | Modes (selected/full/none) | Mean tests selected |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|
| click (`656c391b60`) | 19 | 9 | 9 | 0 | 0 | 59.8 | 58.6 | 2% | 1.0x | 18/1/0 | 96% |
| packaging (`a1527f8bed`) | 10 | 3 | 3 | 0 | 0 | 287.5 | 12.5 | 96% | 22.9x | 6/0/4 | 7% |
| chi (`7a71d40988`) | 12 | 12 | 12 | 0 | 0 | 295.3 | 60.8 | 79% | 4.9x | 11/1/0 | 18% |
| uuid (`2d3c2a9cc5`) | 20 | 9 | 9 | 0 | 0 | 4.5 | 3.9 | 14% | 1.2x | 17/3/0 | 62% |
| **Total** | 61 | 33 | 33 | 0 | 0 | 647.1 | 135.9 | 79% | 4.8x | 52/5/4 | 55% |

Total 4.8x with 0 missed failures: packaging and chi are well over 3x,
click and uuid stay near 1x. See the 2026-12-14 (yonk-85m.16) section.

## How the G3 speedup is counted (decision, bead yonk-e9tv)

The G3 speed number is the Speedup of the **Total** row: the pooled ratio
of all full-suite seconds to all `yonk verify` seconds, over every case that
ran in every repo (`speedup()` and `summarize()` in `run.py`). Sub-second
suites such as uuid, where `go test` build time dominates both sides,
**count like any other suite**: they are not dropped and not reweighted.

- Pooling already weights each case by the seconds it costs, which is what
  an agent waiting on verify feels. uuid is 4.5 of 647.1 full-suite seconds
  (0.7%), so it cannot move the total much either way.
- Dropping suites under a time threshold would choose cases after seeing
  the numbers, and would also drop them from the missed-failure count,
  which they must stay in (uuid has 9 broken cases, all caught).
- A mean of per-repo ratios is not used: it would give a 4 s suite the
  same say as a 300 s one.

Effect on G3: none. The current number stays **4.8x** (647.1 s / 135.9 s)
with uuid counted; without uuid it would be 4.9x (642.6 s / 132.0 s). The
Speedup column was added to the table for this decision; the tables in
`results-js.md` and `results-commit.md` were re-rendered with it, with no
other change.

## Click re-run of 2026-12-19 (bead yonk-q1vu)

Confirmation run of click on `main` at `90be27c` (release build, no source
edits), after the `types.py` self-import fix (yonk-cjxq) and the test-local
subclass fix (yonk-999a), on the same pinned head (`656c391b60`) and the
same 20 revert cases as yonk-pr0x and yonk-mcd1. Load was 0.35 on 4 cores at
the start and 1.0 at the end (1-minute average), with nothing else running;
no case flaked. One case is skipped (`6c4a77ba24`, whose base really fails).

**Missed failures: 0.** 9 broken cases, 9 caught, every `missed_units`
empty.

**Selection is unchanged from yonk-mcd1: no narrowing.** Every case that
ran selects the whole suite (21/21, or 20/20 for the later commits), mean
100%. The three cases that narrowed in yonk-pr0x are still wide:

| Case | Changed source | pr0x | mcd1 | Now |
|---|---|---:|---:|---:|
| `c3535905c7`, `19fd4d6e18` | `shell_completion.py` | 20/21 | 21/21 | 21/21 |
| `0039359443` | `core.py` | 20/21 | 21/21 | 21/21 |
| `bb7be1f6a9` | `core.py` | 19/21 | 21/21 | 21/21 |
| `fc6c7c47ed` | `types.py` | 20/21 | 21/21 | 21/21 |
| `c5cced7b30` | `_termui_impl.py` | 20/21 | 21/21 | 21/21 |
| `a1235aacb1` | `shell_completion.py` | 18/20 | 20/20 | 20/20 |
| the other 12 cases that ran | various | 21/21 or 20/20 | same | same |

| | yonk-mcd1 | Now |
|---|---:|---:|
| Cases run | 19 (1 skipped) | 19 (1 skipped) |
| Broken / caught / missed | 9 / 9 / 0 | 9 / 9 / 0 |
| Flaky | 0 | 0 |
| Mean tests selected | 100% | 100% |
| Full suite (s) | 76.9 | 73.7 |
| `yonk verify` (s) | 79.2 | 74.9 |
| Speedup | 1.0x | 1.0x |

`--why` chain, from a kept clone of `a1235aacb1`
(`yonk verify --base HEAD --why tests/test_basic.py`):
`ZshComplete.format_completion -> ZshComplete -> _available_shells ->
get_completion_class -> shell_complete -> Command._main_shell_completion ->
Command -> tests/test_basic.py:test_help_invalid_default`. As in mcd1, the
last hop is the hub class `Command`: any test that touches it reaches every
member, including `_main_shell_completion`. The wider selection is safe (a
false positive, not a false negative). Why it widened between yonk-pr0x
(`69455e51`) and yonk-mcd1 (`e7acc0d`) was not bisected here; follow-up
filed in the PR description.

`results.json` and the summary table at the top are unchanged: mean
selected is 100%, above the 96% already there, so the replacement rule is
not met. The G3 total stays 4.8x.

## Click re-run of 2026-12-19 (bead yonk-mcd1)

Re-ran only click with current `main` (`e7acc0d`, release build), after
the test-local subclass fix (yonk-999a, #1044) and the own-directory
absolute-import fix (yonk-cjxq, `from types import TracebackType`), on the
same pinned head (`656c391b60`) and the same 20 revert cases. Load was
normal: 0.4 on 4 cores at the start, 1.0 at the end, so `test_echo_via_pager`
did not flake and only one case is skipped (`6c4a77ba24`, whose base really
fails, as before).

**Missed failures: 0.** 9 broken cases, 9 caught, no `missed_units`.

**Selection did not narrow; it got slightly wider.** Every case that ran
selects the whole suite (21/21, or 20/20 for the later commits), mean 100%.
Three cases that narrowed in yonk-pr0x no longer do:

| Case | Changed source | Selected (yonk-pr0x) | Selected now |
|---|---|---:|---:|
| `c3535905c7`, `19fd4d6e18` | `shell_completion.py` | 20/21 | 21/21 |
| `0039359443` | `core.py` | 20/21 | 21/21 |
| `bb7be1f6a9` | `core.py` | 19/21 | 21/21 |
| `fc6c7c47ed` | `types.py` | 20/21 | 21/21 |
| `d2e4a42ff4` | `types.py` | 21/21 | 21/21 |
| `c5cced7b30` | `_termui_impl.py` | 20/21 | 21/21 |
| `2468b70997` | `termui.py` | 21/21 | 21/21 |
| five multi-file cases (`5b9630f50f`, `73e1550065`, `831c8f0948`, `c69643b60c`, `ddede2147c`) | `core.py` and others | 21/21 | 21/21 |
| `a1235aacb1` | `shell_completion.py` | 18/20 | 20/20 |
| `28650344c5` | `docs/conf.py` | full 20/20 | full 20/20 |

Four cases that pr0x skipped under load now run and also select everything
(`701b313160` 20/20, `d1a80aa95c` 20/20, `f14b75063f` 20/20,
`4ece17a107` 20/20).

| | yonk-pr0x (15 cases) | Now |
|---|---:|---:|
| Cases run | 15 | 19 (1 skipped) |
| Broken / caught / missed | 8 / 8 / 0 | 9 / 9 / 0 |
| Flaky | 1 | 0 |
| Mean tests selected | 97% | 100% |
| Full suite (s) | 116.0 | 76.9 |
| `yonk verify` (s) | 121.3 | 79.2 |
| Speedup | 1.0x | 1.0x |

Why no narrowing: in a kept clone of `a1235aacb1`, `yonk verify --why
tests/test_basic.py` gives `FishComplete.format_completion -> FishComplete
-> _available_shells -> get_completion_class -> shell_complete ->
Command._main_shell_completion -> Command -> tests/test_basic.py`. The last
two hops are the hub-class family: any test that touches `Command` reaches
every member of it, including `_main_shell_completion`. Neither fix breaks
that hop. I did not bisect which change (999a, cjxq, or something between
the pr0x build and now) widened the three previously narrowed cases; that
is filed as a follow-up. The wider selection is safe (a false positive, not
a false negative).

`results.json` and the summary table at the top are unchanged: although
load was normal and nothing was missed, this run selects more than the
numbers already there and covers different cases (19 against 15), so
replacing click's entry would not show an improvement; its speedup there
(1.0x) is the same either way.

## Click re-run of 2026-12-14 (bead yonk-pr0x)

Re-ran only click with current `main` (`69455e51`, release build), after
the typed-`__getattr__` and literal-`__dict__`-key fix (#1001, yonk-o2sx)
and the cross-file forwarder fix (#1027), on the same pinned head and cases.
The two blockers #1001 named had **not** landed yet: `from types import
TracebackType` in `src/click/*.py` still resolves to `src/click/types.py`,
and test-local subclasses (`class CustomContext(click.Context)`) still keep
the hub-class family whole. So this re-run measures #1001 and #1027 only.

**Selection did not change.** Every case that ran selects exactly what it
selected in yonk-85m.16:

| Case | Changed source | Selected (yonk-85m.16) | Selected now |
|---|---|---:|---:|
| `c3535905c7`, `19fd4d6e18` | `shell_completion.py` | 20/21 | 20/21 |
| `0039359443` | `core.py` | 20/21 | 20/21 |
| `bb7be1f6a9` | `core.py` | 19/21 | 19/21 |
| `fc6c7c47ed` | `types.py` | 20/21 | 20/21 |
| `d2e4a42ff4` | `types.py` | 21/21 | 21/21 |
| `c5cced7b30` | `_termui_impl.py` | 20/21 | 20/21 |
| `2468b70997` | `termui.py` | 21/21 | 21/21 |
| five multi-file cases (`5b9630f50f`, `73e1550065`, `831c8f0948`, `c69643b60c`, `ddede2147c`) | `core.py` and others | 21/21 | 21/21 |
| `a1235aacb1` | `shell_completion.py` | 18/20 | 18/20 |
| `28650344c5` | `docs/conf.py` | full 20/20 | full 20/20 |

| | yonk-85m.16 (same 15 cases) | Now |
|---|---:|---:|
| Cases run | 15 | 15 (5 skipped) |
| Broken / caught / missed | 7 / 7 / 0 | 8 / 8 / 0 |
| Flaky | 0 | 1 |
| Mean tests selected | 97% | 97% |
| Full suite (s) | 53.7 | 116.0 |
| `yonk verify` (s) | 52.6 | 121.3 |
| Speedup | 1.0x | 1.0x |

**Missed failures: 0.** The machine was shared with about eight build
jobs (load 12 to 13 on 4 cores), so every pytest run took about twice as
long as in yonk-85m.16; compare the ratio, not the seconds. Under that
load click's pager test (`tests/test_utils.py::test_echo_via_pager`,
"Exception in generator argument") fails often: it made one case flaky
(`5b9630f50f`, full suite failed once and passed on the rerun), and it
failed twice at the base for four cases that ran in yonk-85m.16
(`701b313160`, `d1a80aa95c`, `f14b75063f`, `4ece17a107`), so the harness
skipped them. The same pager test failed twice in the full and the
`yonk verify` run of the `docs/conf.py` case (`28650344c5`, mode `full`),
so it counts as broken (and caught) this time, against 7 broken cases
before. `6c4a77ba24` is skipped as before (its base really fails).
An earlier run on the same build skipped eight cases for the same reason;
its 12 shared cases selected the same files as well.

`results.json` and the summary table at the top keep the yonk-85m.16
numbers: this run has fewer cases and twice-as-slow seconds, so it would
make the pooled G3 total incomparable. Since selection is identical, click's
speedup there (1.0x) is unchanged anyway.

Note (2026-12-19, yonk-qzsc): click's `test_echo_via_pager` is now
deselected on both sides (`deselect` in `repos.toml`), so later click runs
no longer lose base cases to it. The numbers above predate the change; the
bench was not re-run.

Why click stays at 1.0x: as #1001 found, after its fix no library symbol
mentions every hub-class member, but the `types.py` self-import and the
test-local subclasses still join the families, and beyond those the paths
are real (every CLI test goes through `Context.invoke`, parsing and
`Parameter.type_cast_value`) or name collisions (`kwargs.update` to
`ProgressBar.update`; `convert`, `invoke`). Re-run once both blockers merge;
expect little narrowing even then.

## Run of 2026-12-14 (bead yonk-85m.16)

Re-run with current `main` (`ab9f0fd5`, release build), after the click
hub-class fix (#882, yonk-8kfb), the chi per-function selection (#873,
yonk-69np), the packaging `tags.py` fix (#913, yonk-2825) and the
dev-tooling fix (#887, yonk-7go5), on the same pinned heads and cases as the
2.4x run below (yonk-85m.15), and after the chi-only re-run (yonk-ka6b).

| Repo | Full suite (s) | `yonk verify` (s) | Saved | Speedup | Before (yonk-85m.15) |
|---|---:|---:|---:|---:|---:|
| click | 59.8 | 58.6 | 2% | 1.0x | -2% (1.0x) |
| packaging | 287.5 | 12.5 | 96% | 22.9x | 78% (4.6x) |
| chi | 295.3 | 60.8 | 79% | 4.9x | 53% (2.1x); yonk-ka6b 68% (3.2x) |
| uuid | 4.5 | 3.9 | 14% | 1.2x | 16% (1.2x) |
| **Total** | 647.1 | 135.9 | 79% | **4.8x** | 59% (2.4x) |

**Missed failures: 0** (33 broken cases, 33 caught, 0 missed failing test
files or packages). No case counted as flaky: the harness now re-runs a
failing full suite once, and every failure repeated. The click case that
was a flake last time (`0039359443`) passed this time. One click case
(`6c4a77ba24`) is skipped as before, because its full suite fails at the base.

**The total is over 3x (4.8x), so the G3 speed target is met** on these
cases, with the same failures caught.

How the run was made: the shared machine ran out of disk during the first
full run (cases failed at `git reset` and "full suite fails at the base"
from no space), so each repo was re-run on its own with `--only <repo>`
once there was space, and `results.json` joins those four runs (each repo's
run time is under `runs`). Each repo's numbers come from one complete run of
all its cases, with the machine lightly loaded. The full-suite totals are
close to the yonk-85m.15 run (647 s against 669 s), so the speedups
compare. The run used the harness as of `ab9f0fd5`; the later main change
that re-runs a failing `yonk verify` once would not have changed anything
here (no case had a verify-only failure).

What changed:

- **packaging, 4.6x to 22.9x.** #913 cut the `tags.py` case `08c75d0881`
  from 35 of 35 test files (28.4 s) to 3 (1.9 s). #887 made the
  `benchmarks/utils.py` case `97acbde30c` mode `none` (0.04 s instead of a
  25.5 s full-suite fallback). Packaging now has 4 `none` cases and no
  `full` case.
- **chi, 2.1x (3.2x in the yonk-ka6b chi re-run) to 4.9x.** #873 is the
  cause, as yonk-ka6b showed: the shared-helper cases (`compress.go`,
  `wrap_writer.go`, `content_charset.go`) select 1 to 4 test files instead
  of 27 to 31, and the one-file middleware cases take about 0.4 s each. The
  selection is the same as in yonk-ka6b; this run's seconds are lower than
  that one's because the machine was less busy (median chi full suite 26.5 s,
  against 39.4 s there and 27.1 s in yonk-85m.15), so compare with
  yonk-85m.15 for seconds.
- **click, still 1.0x.** #882 does not narrow click, as its PR said:
  `click._compat._is_compat_stream_attr` calls `getattr(stream, attr)` with
  a computed name, and it is reachable from every test, so every method of
  the hub classes stays reachable. Cases still select 18 to 21 of 20 to 21
  test files.
- **uuid** is unchanged, as expected (no fix touched it).

Largest remaining cause per repo (the total is over 3x, so these are
optional):

- **click (computed `getattr`).** As above. The fix proposed in #882 is to
  treat `getattr(obj, param)` as naming only the string literals callers
  pass for `param`.
- **chi (`tree.go` and the throttle test).** Two cases take 55 of the 61 s.
  The `tree.go` case (`96afd85283`) selects 28 of 36 files, which is real
  reachability through the router, and at 28.8 s it is still a little
  slower than the 26.5 s full suite because verify runs two `go test`
  commands one after the other (the follow-up yonk-ka6b filed). The
  `throttle.go` case (`46295d0582`) selects 1 file and still takes 26.4 s,
  because that test itself is the slow one.
- **packaging.** The 8-file `_parser.py` case (4.7 s) is the slowest left;
  nothing large remains.
- **uuid (per-run overhead).** Unchanged: one Go package whose suite runs
  in under half a second, so `go test` build time dominates both sides.

## Chi re-run of 2026-12-14 (bead yonk-ka6b)

Re-ran only chi with current `main` (`0cb4e1b2`), after the Go
shared-middleware fix (#873, yonk-69np), on the same pinned head and twelve
cases. The other three repos keep their yonk-85m.15 records. `yonk verify`
caught 12 of 12 broken cases, with 0 missed failing packages and 0 flaky
cases.

The machine was shared with other jobs for this run, so every `go test` took
about 1.4x as long as in yonk-85m.15 (median full suite 39.4 s instead of
27.1 s), and each `yonk verify` run had about 2.5 s more fixed cost. Compare
the ratios, not the seconds. Because of that, the Total row of that run mixes
chi's slower seconds with the older seconds for the other repos.

| Case | Changed file | Selected before | Selected now | Full (s) | `yonk verify` (s) |
|---|---|---:|---:|---:|---:|
| `7a71d40988` | `middleware/compress.go` | 31/36 | 1/36 | 41.3 | 4.3 |
| `96afd85283` | `tree.go` | 29/36 | 28/36 | 41.4 | 62.3 |
| `9f8adb1aab` | `middleware/wrap_writer.go` | 27/34 | 4/34 | 37.7 | 3.4 |
| `6075570612` | `middleware/content_charset.go` | 27/32 | 2/32 | 38.9 | 3.0 |
| `46295d0582` | `middleware/throttle.go` | 1/32 | 1/32 | 36.7 | 28.7 |
| `fff8bb28cb` | `middleware/deprecation.go`, `sunset.go` | full | full | 22.2 | 21.2 |
| six other cases | one middleware file each | 1 | 1 | 33.8 to 40.3 | 2.5 to 4.2 |

| | Before (yonk-85m.15) | Now (yonk-ka6b) |
|---|---:|---:|
| Mean tests selected | 38% | **18%** |
| Full suite (s) | 300.3 | 450.9 |
| `yonk verify` (s) | 140.5 | 142.7 |
| Saved | 53% | **68%** |
| Speedup | 2.1x | **3.2x** |

If chi's seconds are scaled back to the earlier machine speed (times
300.3 / 450.9), chi's `yonk verify` total is about 95 s, and the four-repo
total is 668.9 s against about 229 s: **2.9x**, up from 2.4x.

What changed: the three shared-helper cases yonk-69np targeted
(`compress.go`, `wrap_writer.go`, `content_charset.go`) dropped from 27 to
31 test files to 1 to 4, and from about 27 s to about 3 to 4 s each.

What still costs time:

- **`tree.go` (62.3 s against a 41.4 s full suite).** It still selects
  28 of 36 files, which is real reachability through the router. It is now
  slower than the full suite: the selection spans the root package and
  `middleware` with different `-run` lists, so `yonk verify` runs two
  `go test` commands one after the other, while `go test ./...` runs the
  packages in parallel. In yonk-85m.15 the same case was already a little
  slower (28.8 s against 27.3 s). Filed as a follow-up.
- **`throttle.go` (28.7 s).** It selects one file, but that file is the
  slow throttle test, so nothing can be cut.
- **`deprecation.go` and `sunset.go`.** The change reaches every test file,
  so verify runs the whole suite (mode `full`).

## Run of 2026-12-14 (bead yonk-85m.15)

Re-run with current `main` (`dae6de76`), after the click attribute-use fix
(#867) and the packaging no-tests fix (#865), on the same pinned heads and
cases as the 1.8x run below.

| Repo | Full suite (s) | `yonk verify` (s) | Saved | Speedup | Before (yonk-85m.14) |
|---|---:|---:|---:|---:|---:|
| click | 64.1 | 65.3 | -2% | 1.0x | 1% (1.0x) |
| packaging | 300.1 | 65.1 | 78% | 4.6x | 50% (2.0x) |
| chi | 300.3 | 140.5 | 53% | 2.1x | 53% (2.1x) |
| uuid | 4.4 | 3.7 | 16% | 1.2x | 15% (1.2x) |
| **Total** | 668.9 | 274.6 | 59% | **2.4x** | 46% (1.8x) |

**Missed failures: 0.** The table counts one click case as missed
(`0039359443`, a revert of an `Option.__init__` help-text change), but it is
a flaky test, not a selection miss: the full run failed only in
`tests/test_utils.py::test_echo_via_pager[test5-less]` (pager subprocess
output, unrelated to the change), `yonk verify` selected `tests/test_utils.py`
and it passed, and `missed_units` is empty. The same case passed in the
previous run, and 30 local re-runs of that test on the same tree all passed.
So no P0 bead was needed; a follow-up makes the harness re-run a failing
full suite once so a flake is not counted as broken.

What changed:

- **packaging, 2.0x to 4.6x.** #865 turned the three `noxfile.py` cases into
  mode `none` (0 of 35 files, under 0.2 s instead of about 30 s).
- **click, still 1.0x.** #867 did not change click's selection: cases still
  select 18 to 21 of 20 to 21 test files. The changes are in `core.py`,
  `types.py`, `shell_completion.py` and `_termui_impl.py`, which tests reach
  through the hub classes (`Context`, `Command`, `Option`) rather than through
  `click/__init__`, so the package-level narrowing has nothing to cut.
- **chi and uuid** are unchanged, as expected (no fix touched them).

The total is still under 3x. Largest remaining cause per repo:

- **click (hub classes).** Every test builds a `Command` and invokes it with
  `Context`, so a change to any method of those classes, or to a module they
  import, reaches nearly every test file. Already filed as yonk-8kfb
  (method-level dependencies for hub classes).
- **packaging (`tags.py` and `benchmarks/`).** Two cases now take 54 of the
  65 s: `08c75d0881` changes `tags.py` and selects 35 of 35 files (28.4 s),
  and `97acbde30c` changes `benchmarks/utils.py`, which reaches no test and
  still falls back to the full suite (25.5 s). The second is yonk-7go5; the
  first is filed as a follow-up of this run.
- **chi (shared middleware helpers).** Unchanged from the last run: changes to
  `wrap_writer.go`, `content_charset.go`, `compress.go` and `tree.go` select
  27 to 31 files including the slow throttle tests. Already filed as
  yonk-69np.
- **uuid (per-run overhead).** One Go package whose suite runs in under half a
  second, so `go test` build time dominates both runs. It weighs 0.7% of the
  total, so it cannot move the 3x result; filed as a follow-up to decide
  whether sub-second suites should count toward the gate.

## Run of 2026-12-13 (bead yonk-85m.14)

Re-run with current `main`, after the Go `-run` fix (yonk-85m.12) and the
Python package re-export fix (yonk-85m.13), on the same pinned heads and cases
as the run in PR #842. `yonk verify` caught all 33 broken cases and missed 0
(0 missed failing test files or packages), so no P0 bead was needed.

| Repo | Full suite (s) | `yonk verify` (s) | Saved | Speedup | Before (PR #842) |
|---|---:|---:|---:|---:|---:|
| click | 81.1 | 80.5 | 1% | 1.0x | 0% |
| packaging | 335.6 | 167.1 | 50% | 2.0x | 51% |
| chi | 302.0 | 142.7 | 53% | 2.1x | 0% |
| uuid | 4.8 | 4.0 | 15% | 1.2x | 11% |
| **Total** | 723.5 | 394.4 | 46% | **1.8x** | 25% (1.3x) |

The Go `-run` fix moved chi from 0% to 53%: six of its twelve cases now
run in under a second instead of 27 s. The total is still under 3x. Largest
remaining cause per repo:

- **click (selected fraction).** 96% of test files are selected on average:
  every test does `import click`, and `click/__init__.py` imports every
  module, so a change to any module (`shell_completion.py`, `types.py`,
  `core.py`) still reaches nearly every test file. Narrowing needs
  attribute-level use (`click.Choice` reaches `types.py`) rather than
  module-level reachability through the package `__init__`. The suite also
  takes only 2 to 6 s, so per-run pytest startup is a large share.
- **packaging (fallback to the full suite).** The 4 cases that change only
  `noxfile.py` or `benchmarks/utils.py` hit "changed code reaches no test"
  and run all 35 files (about 120 s of the 167 s). The 5 cases that select
  tests run in 1 to 5 s against 31 to 36 s. One `tags.py` case still selects
  35 of 35.
- **chi (selected fraction).** Changes to shared middleware helpers
  (`wrap_writer.go`, `content_charset.go`, and one of the two `compress.go` cases) and `tree.go`
  select 27 to 31 of 32 to 36 test files, which includes the slow throttle
  tests (about 26 s of the 27 s suite). A `throttle.go` change selects one
  file and still takes 26.6 s, because that test itself is the slow one.
- **uuid (per-run overhead).** One Go package whose full suite runs in 0.1 to
  0.4 s, so `go test` build time dominates both runs and there is little to
  save.
