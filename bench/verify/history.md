# How much `yonk verify` would skip on 10 busy repos

Bead yonk-z9wn5.4, December 2026. We replayed the last 50 changes of each repo
with `yonk verify --history 50` and counted the test files it would select.

These are counts of test files, not minutes. No tests ran.

The table starts with the median repo. In 6 of the 8 repos with a result, the
median change selected 97% or more of the test files. Two repos have no result.

<!-- table:begin -->
| Repo (commit) | Language | Replayed, of 50 | Median share selected | Mean share selected | Full runs | Top reason for a full run |
|---|---|---:|---:|---:|---:|---|
| **Median repo:** home-assistant/core (`405d451f6e`) | Python | 50 | 100.0% | 80.0% | 31 | `changed *.json` (25 commits) |
| kubernetes/kubernetes (`f559784903`) | Go | 50 | 3.4% | 30.8% | 12 | `changed *.go` (4 commits) |
| temporalio/temporal (`3d5633b060`) | Go | 50 | 83.4% | 72.6% | 17 | `changed go.mod` (8 commits) |
| apache/airflow (`ec2430922c`) | Python | 50 | 97.5% | 81.2% | 23 | `changed *.json` (9 commits) |
| backstage/backstage (`c084432725`) | TypeScript | 50 | 99.5% | 91.6% | 25 | `changed yarn.lock` (12 commits) |
| open-telemetry/opentelemetry-collector-contrib (`f74d34fe30`) | Go | 50 | 100.0% | 88.0% | 44 | `changed go.mod` (21 commits) |
| supabase/supabase (`2bf7139575`) | TypeScript | 50 | 100.0% | 95.2% | 33 | `changed *.mdx` (14 commits) |
| mlflow/mlflow (`e47b8f21b7`) | Python | 50 | 100.0% | 99.5% | 34 | `changed *.json` (31 commits) |
| microsoft/vscode (`6fe227983f`) | TypeScript | no result: timed out after 10 minutes, at commit 1 of 50 | | | | |
| vercel/next.js (`f4e2a01463`) | TypeScript | no result: yonk was killed by SIGKILL after its memory grew to 11.3 GiB | | | | |

The median repo is the median of the 8 repos with a result, not of all 10.

Reasons for full runs found in 3 or more repos:

| Reason | Repos, at least | Commits, at least |
|---|---:|---:|
| `changed *.txt` | 6 | 13 |
| `changed *.json` | 5 | 69 |
| `changed *.yml` | 5 | 25 |
| `changed *.yaml` | 5 | 22 |
| `changed package.json` | 4 | 15 |
| `changed go.mod` | 3 | 31 |
| `changed go.sum` | 3 | 24 |
| `changed code reaches no test` | 3 | 7 |
| `changed *.ts` | 3 | 4 |

Yonk's source was last changed in `abb08b52ad`.
<!-- table:end -->

- **Share selected** is test files selected out of all test files in that
  commit. Lower means more skipped; 100% means nothing was.
- **Full runs** are commits where Yonk gave up on selecting and took every test.
  A commit can also reach 100% without one, when the change touches everything.
- **Top reason** is the kind of file or cause named most often in the repo's full
  runs. One full run can name several.
- The reason counts are **lower bounds**. Yonk names at most three paths per
  commit and only counts the rest.
- A commit that could not be replayed has no share. It is left out of the
  averages, never counted as 0%.

**The poor results.** In supabase, opentelemetry-collector-contrib,
home-assistant and mlflow the median change selected 100% of the test files, so
for a typical change Yonk skips nothing. mlflow is the worst: 99.5% on average.
backstage (99.5%) and airflow (97.5%) are close behind.

**What causes the full runs**

- Manifests and lockfiles (`go.mod`, `go.sum`, `package.json`): a dependency
  change can break any test, so a full run is right.
- Data files (`*.json`, `*.txt`, `*.yaml`): code may read them at run time, and
  Yonk cannot see where. One locale file, `en.json`, is named in 30 of mlflow's
  34 full runs.
- CI, linter and changelog files (most of the `*.yml`): 26 full runs in 4 repos
  named nothing else. Most of these files cannot change a test result.
- Source files (`*.ts`, `*.go`): all of those named had been deleted in the
  commit. Yonk's test map covers the new version only, so it does not know them.
- Changed code that reaches no test: Yonk cannot tell "untested" from "a link it
  missed", so it runs everything.

### `vercel/next.js`: no result

Yonk ran out of memory on the first of the 50 commits, in three runs out of
three. The kernel log has each kill, with Yonk at 11.2, 13.1 and 11.3 GiB; the
machine allows 13.4 GiB for everything running on it. Two stack traces taken
while the memory grew both show Yonk building its import graph, following
re-exported names from file to file (`Resolver::open` and `export_in` in
`crates/yonk-core/src/verify/graph.rs`). A bigger machine might finish it; we
did not have one.

### `microsoft/vscode`: no result

Yonk had not finished the first of the 50 commits when the 10-minute limit
ended. An earlier run was stopped by hand after 26 minutes, still on the first
commit. Memory stayed near 1.1 GiB, so here the problem is time. We did not look
for the cause. Other replays were running on the same 4 cores both times.

## How the repos were chosen

They are the 10 repos and commits of `bench/main-breaks/repos.toml`, unchanged:
4 TypeScript, 3 Python and 3 Go. That list was frozen on 2026-12-24 for another
question, before any selection number existed. Each repo is busy, has a
permissive licence and has a real test suite. `repos-history.toml` was committed
before the first replay, and no repo was swapped afterwards.

Each repo had up to 45 minutes, vscode less (see above). A repo can be replayed
in parts that run side by side (`--parts`). Yonk replays each commit on its own,
so this changes the time taken and not the numbers: replayed in two parts,
opentelemetry-collector-contrib gave the same 50 rows as in one. Only airflow's
saved result is in parts (three).

The 50 changes are the last 50 first-parent commits up to the pinned commit,
each compared with its first parent.

## Limits

- **A small share is not proof of a safe selection.** This page does not check
  whether a skipped test would have failed. `mutants-ts.md` does, on other repos:
  in apollo-server Yonk missed 550 failing tests, because it cannot parse
  `class X<in out T>`. None of the four TypeScript repos here has such a class
  (`history.py` searches each clone for it), but other gaps are possible.
- **Test files are those Yonk recognises**, whether or not it can run that
  repo's test runner.
- **One stretch of history.** 50 commits are a few days in these repos. Another
  50 can look different.

## Rebuild it

```bash
cargo build --release -p yonk
python3 -I bench/verify/history.py --work /tmp/history     # replay; skips saved results
python3 -I bench/verify/history.py --render                # rewrite the tables from the JSON
python3 -I bench/verify/history.py --check                 # exit 1 if they are stale
python3 -m unittest discover -s bench/verify -p 'test_history.py'
```

`history/` holds one file per repo with Yonk's own JSON, unedited. Add
`--only OWNER/REPO` for one repo and `--force` to replay a saved one. Replaying
needs network access to GitHub; rendering and the tests do not.
