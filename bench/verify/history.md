# How much `yonk verify` would skip on 10 busy repos

Bead yonk-z9wn5.4, December 2026. We replayed the last 50 changes of each repo
with `yonk verify --history 50` and counted the test files it would select.

These are counts of test files, not minutes. No tests ran.

The table starts with the median repo. In most of the repos with a result, the
typical change selected nearly every test file.

<!-- table:begin -->
| Repo (commit) | Language | Replayed, of 50 | Median share selected | Mean share selected | Full runs | Top reason for a full run |
|---|---|---:|---:|---:|---:|---|
| **Median repo:** home-assistant/core (`405d451f6e`) | Python | 50 | 100.0% | 80.0% | 31 | `changed *.json` (25 commits) |
| kubernetes/kubernetes (`f559784903`) | Go | 50 | 3.4% | 30.8% | 12 | `changed *.go` (4 commits) |
| temporalio/temporal (`3d5633b060`) | Go | 50 | 83.4% | 72.6% | 17 | `changed go.mod` (8 commits) |
| backstage/backstage (`c084432725`) | TypeScript | 50 | 99.5% | 91.6% | 25 | `changed yarn.lock` (12 commits) |
| open-telemetry/opentelemetry-collector-contrib (`f74d34fe30`) | Go | 50 | 100.0% | 88.0% | 44 | `changed go.mod` (21 commits) |
| supabase/supabase (`2bf7139575`) | TypeScript | 50 | 100.0% | 95.2% | 33 | `changed *.mdx` (14 commits) |
| mlflow/mlflow (`e47b8f21b7`) | Python | 50 | 100.0% | 99.5% | 34 | `changed *.json` (31 commits) |
| microsoft/vscode (`6fe227983f`) | TypeScript | no result: no saved result | | | | |
| vercel/next.js (`f4e2a01463`) | TypeScript | no result: yonk exited with -9: | | | | |
| apache/airflow (`ec2430922c`) | Python | no result: no saved result | | | | |

The median repo is the median of the 7 repos with a result, not of all 10.

Reasons for full runs found in 3 or more repos:

| Reason | Repos, at least | Commits, at least |
|---|---:|---:|
| `changed *.yml` | 5 | 25 |
| `changed *.txt` | 5 | 10 |
| `changed *.json` | 4 | 60 |
| `changed *.yaml` | 4 | 15 |
| `changed go.mod` | 3 | 31 |
| `changed go.sum` | 3 | 24 |
| `changed package.json` | 3 | 13 |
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

**The poor results.** In supabase, opentelemetry-collector-contrib and
home-assistant the median change selected 100% of the test files, so for a
typical change Yonk skips nothing. backstage is close behind at 99.5%.

**No result: `vercel/next.js`.** Yonk ran out of memory on the first of the 50
commits, in two runs out of two. The kernel log has both kills: one at 11.2 GiB
and one at 13.1 GiB, on a machine that allows 13.4 GiB for everything. A stack
trace taken twice while the memory grew shows Yonk building its import graph
(`Resolver::open` and `export_in` in `crates/yonk-core/src/verify/graph.rs`),
following re-exported names from file to file. A bigger machine might finish it;
we did not have one.

## How the repos were chosen

They are the 10 repos and commits of `bench/main-breaks/repos.toml`, unchanged:
4 TypeScript, 3 Python and 3 Go. That list was frozen on 2026-12-24 for another
question, before any selection number existed. Each repo is busy, has a
permissive licence and has a real test suite. `repos-history.toml` was committed
before the first replay, and no repo was swapped afterwards.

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
