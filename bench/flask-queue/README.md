# Replaying Merget's Flask queue benchmark with `yonk queue`

[Merget's benchmark](https://merget.ai/benchmarks/flask-merge-queue) queued 20
Flask pull requests on Flask 3.0.3, once through Merget and once through GitHub's
merge queue. The inputs are public in
[MergetAI/flask-queue-demo-v2](https://github.com/MergetAI/flask-queue-demo-v2).
`replay.py` queues the same 20 heads, in the same opening order, in a local bare
repository and runs `yonk queue run` with the steps of their test job.

**Result: 18 of the 20 landed. Yonk sent #14 and #16 back for merge conflicts.**
Resolving them is work left to do; Yonk does not fix conflicts with AI. Plain
`git merge-tree` also conflicts on both, in the same files. All nine runs landed
and sent back the same pull requests, and every final main passed its tests
(497 passed, 2 skipped).

## Runs

Three runs of each setting, taking turns. Raw results are in [`results/`](results/).

| `--max-batch` | Run | Test runs | Runner-seconds | First enqueue to last landing | Landed | Sent back |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 1 | 18 | 45.8 | 51.3 s | 18 | #14, #16 |
| 1 | 2 | 18 | 45.0 | 50.5 s | 18 | #14, #16 |
| 1 | 3 | 18 | 44.0 | 49.2 s | 18 | #14, #16 |
| 4 | 1 | 9 | 23.1 | 28.2 s | 18 | #14, #16 |
| 4 | 2 | 9 | 22.2 | 27.1 s | 18 | #14, #16 |
| 4 | 3 | 9 | 22.2 | 27.1 s | 18 | #14, #16 |
| 8 | 1 | 9 | 23.8 | 29.1 s | 18 | #14, #16 |
| 8 | 2 | 9 | 21.9 | 26.7 s | 18 | #14, #16 |
| 8 | 3 | 9 | 22.0 | 26.9 s | 18 | #14, #16 |

Why the two were sent back, in every run:

- #14: conflicts with main in `src/flask/helpers.py`.
- #16: conflicts with main in `src/flask/app.py` and `tests/test_request.py`.

No test run failed and nothing was retried. Batches of up to 4 and up to 8 took
the same number of test runs here: the batches differ only at the start.

## Merget's published numbers

| | Merget | GitHub queue | `yonk queue`, `--max-batch 8` (median) |
| --- | --- | --- | --- |
| Landed | 20 | 20 | 18, and 2 sent back |
| Test jobs | 6 | 19 | 9 |
| Runner-seconds | 73 | 222 | 22 |
| First admission to last landing | 45 min 15 s | 5 min 31 s | 27 s |
| AI tokens | 2.38 million | see below | 0 |

The columns are not like for like. Read them with these differences:

- **Fewer pull requests landed.** Both of their runs resolved conflicts and
  landed all 20. Merget's token data lists conflict fixes for #10, #14 and #16.
  Yonk merged #10 on its own, in a different landing order from theirs.
- **No GitHub Actions.** Nothing here waits for a runner, checks out the
  repository or sets up Python, and the dependencies are downloaded before the
  clock starts. Our runner-seconds are only the job's two `pip install` steps
  and `pytest`; theirs are whole job durations. Do not compare the seconds as if
  they measured the same work.
- **No GitHub API.** Merget reports that GitHub rate-limited its run, so its
  45 minutes includes that wait. The local queue makes no API calls.
- **A different machine:** 4 CPUs and 15.7 GB, Linux, Python 3.12.3,
  Git 2.43.0, shared with other work (`results/machine.json`, and the load
  average at the start of each run).
- **Tokens.** Their 2.38 million covers conflict fixes (42,910) and
  investigations of findings. The GitHub setup used Codex outside the queue to
  fix conflicts (697,950). This replay used no AI and leaves the two
  conflicting pull requests unfixed.
- **Job counts** leave out Merget's two jobs that verified fixes, and pull
  request checks on both sides. The replay has no pull request checks.

## What was checked

The script tests each final main again from a fresh clone, on its own. For each
landed pull request it also checks, and records under `changes` in each result:

- its head is an ancestor of the final main;
- its merge commit added and removed the same lines as the pull request itself
  did against its merge base;
- which of its added lines are no longer in the final main, and which later pull
  request removed them.

All 18 passed the first two in every run. In `batch8-run1`, a few lines of #1,
#3 and #4 are gone from the final main; each was removed by a later pull request
(#18, #4 and #9).

## Run it again

From the root of the Yonk repository.

Needs Git 2.38 or later, Python 3.12, `yonk`, and network access to GitHub and
PyPI for the setup.

```bash
python3 bench/flask-queue/replay.py --yonk path/to/yonk --out /tmp/flask-results
```

The first argument, if given, is an empty directory to work in. `--runs` and
`--batches` change what is run. The committed results come from a release build
of `yonk`, run from this repository.
