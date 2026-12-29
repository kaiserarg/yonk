# Merge driver time on nest `5d1b19bca65c`

Bead yonk-f9n1q, measured 2026-12-24. This merge (`master` into `v12.0.0`)
starts the merge driver for 115 files. Each driver run used to ask git for the
merge base and for recorded refactors, which walks the history. Since
`fc935675` (bead yonk-lzj8f) the first run of a merge looks them up and the
others read the answer from `.git/yonk-merge-facts`.

**The median driver call went from 158.4 ms to 35.1 ms, and the whole merge from
14.48 s to 5.23 s.**

| Release build | Driver calls | Median ms per call | Mean ms per call | p90 ms | `git merge` wall |
| --- | ---: | ---: | ---: | ---: | ---: |
| Before | 115 | 158.4 | 123.7 | 237.6 | 14.48 s |
| After | 115 | 35.1 | 43.5 | 93.2 | 5.23 s |
| Main at `50edeee` | 115 | 34.3 | 43.2 | 94.5 | 5.21 s |

Five runs of each build. "Median ms" is the median of the five per-run medians,
"mean ms" the median of the five per-run means, the wall time the median of the
five runs, and p90 is over all 575 calls. All three builds leave the same 66
files unmerged and the same `git diff HEAD`.

| Run | 1 | 2 | 3 | 4 | 5 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Before, median ms | 158.8 | 150.1 | 160.7 | 158.4 | 149.7 |
| After, median ms | 35.7 | 35.1 | 32.2 | 37.7 | 32.4 |
| Main, median ms | 34.8 | 40.2 | 33.1 | 34.3 | 32.4 |
| Before, mean ms | 123.9 | 123.7 | 125.2 | 121.2 | 122.5 |
| After, mean ms | 43.5 | 46.6 | 41.5 | 44.1 | 39.2 |
| Main, mean ms | 42.9 | 48.9 | 44.3 | 43.2 | 39.6 |
| Before, wall s | 14.48 | 14.54 | 14.62 | 14.19 | 14.29 |
| After, wall s | 5.23 | 5.77 | 5.02 | 5.32 | 4.71 |
| Main, wall s | 5.16 | 5.86 | 5.33 | 5.21 | 4.76 |

## What was compared

- **Not a build of `fc935675` itself.** The clone used here was shallow and did
  not hold that commit. "After" is the public sync commit that carries it,
  `66b7154`. "Before" is the same tree with `crates/yonk/src/merge_cmd.rs` from
  the sync's parent, `244ed12`. Every change the sync makes to that file is
  yonk-lzj8f's, so the two builds differ by the lookup and nothing else.
- **Don't compare with the "about 85 ms" in `docs/BENCHMARK.md`.** That figure
  (9.5 s for the merge, also 115 calls) comes from an earlier build and another
  run; only the rows above share a machine and a method.
- A call is timed by git's own trace, from starting the driver's shell to its
  exit, so process start is included. Tracing is off inside the driver. One
  untraced merge per build took 14.26 s, 5.11 s and 5.08 s, so tracing does not
  distort the result.
- One uncounted merge per build warmed the page cache. The order of the builds
  was reversed every other run, and no other build or benchmark was running.
- The nest clone was a full bare clone already on the machine, with one pack and
  no commit-graph file. History walks are
  cheaper with a commit-graph, so the saving would be smaller there.

## Machine

Shared cloud container: 4 vCPUs, Intel Xeon at 2.10 GHz, 15 GB of memory, Linux
6.18.44, git 2.43.0, cargo 1.101.0, Python 3.13.18.

## Commands

From the root of a yonk checkout; `PUBLIC` is a checkout of the public repo:

```bash
W=/tmp/nestbench; mkdir -p $W/bin $W/before $W/after $W/main
git clone --bare https://github.com/nestjs/nest $W/nest.git
git -C $PUBLIC archive 66b7154 | tar x -C $W/after
git -C $PUBLIC archive 66b7154 | tar x -C $W/before
git -C $PUBLIC show 244ed12:crates/yonk/src/merge_cmd.rs > $W/before/crates/yonk/src/merge_cmd.rs
git archive 50edeee | tar x -C $W/main
for v in before after main; do   # a target directory each: a shared one reuses the first build
  (cd $W/$v && cargo build --release -p yonk --locked && cp target/release/yonk $W/bin/yonk-$v)
done
python3 nest_time.py $W/nest.git $W/work 5 \
  before=$W/bin/yonk-before after=$W/bin/yonk-after main=$W/bin/yonk-main   # about 3 minutes
```

`nest_time.py`, saved anywhere and run from the checkout's root (it deletes and
recreates its second argument, the work directory):

```python
import json, os, shutil, statistics as st, subprocess, sys, time
from pathlib import Path
sys.path.insert(0, "bench/e2e")
import run as e2e  # git_env() and yonk_attributes(): the e2e benchmark's own setup

M = "5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d"
src, work, runs = sys.argv[1], Path(sys.argv[2]), int(sys.argv[3])
bins = dict(a.split("=") for a in sys.argv[4:])
shutil.rmtree(work, ignore_errors=True); work.mkdir(parents=True)
git = e2e.git
for v, y in bins.items():
    d = work / v
    git(work, "clone", "-q", "--shared", "--no-checkout", src, str(d))
    git(d, "config", "rerere.enabled", "false")
    # Trace git only, not the git commands the driver runs.
    git(d, "config", "merge.yonk.driver", f"GIT_TRACE2_EVENT=0 {y} merge --marker-size %L %O %A %B %P")
    git(d, "checkout", "-q", "-f", "--detach", M + "^1")
    attrs = e2e.yonk_attributes(y, (d / ".gitattributes").read_text() if (d / ".gitattributes").exists() else "")
    (d / ".git/info").mkdir(exist_ok=True)
    (d / ".git/info/attributes").write_text(attrs)

def once(v, traced):
    d, log = work / v, work / f"{v}.trace"
    git(d, "reset", "-q", "--hard"); git(d, "clean", "-qfdx")
    shutil.rmtree(d / ".git/yonk", ignore_errors=True)
    (d / ".git/yonk-merge-facts").unlink(missing_ok=True); log.unlink(missing_ok=True)
    env = e2e.git_env()
    if traced: env["GIT_TRACE2_EVENT"] = str(log)
    t = time.perf_counter()
    git(d, "merge", "--no-commit", "--no-ff", "-q", M + "^2", check=False, env=env)
    wall = time.perf_counter() - t
    un = len(git(d, "diff", "--name-only", "--diff-filter=U").stdout.split())
    tree = git(d, "diff", "HEAD").stdout
    facts = (d / ".git/yonk-merge-facts").exists()
    ms = []
    if traced:
        ids = set()
        for e in map(json.loads, log.read_text().splitlines()):
            if e["event"] == "child_start" and any("yonk-" in a and " merge " in a for a in e["argv"]): ids.add((e["sid"], e["child_id"]))
            if e["event"] == "child_exit" and (e["sid"], e["child_id"]) in ids: ms.append(e["t_rel"] * 1000)
    return dict(v=v, wall=wall, ms=ms, unmerged=un, diff=hash(tree), facts=facts)

for v in bins: once(v, False)  # warm the page cache; not counted
out = {(v, t): [] for v in bins for t in (True, False)}
for i in range(runs):
    order = list(bins) if i % 2 == 0 else list(bins)[::-1]
    for v in order: out[v, True].append(once(v, True))
for i in range(1):
    for v in bins: out[v, False].append(once(v, False))
for v in bins:
    T = out[v, True]
    print(v, "calls", {len(r["ms"]) for r in T}, "unmerged", {r["unmerged"] for r in T}, "facts file", {r["facts"] for r in T}, "result", {r["diff"] for r in T})
    print("  median ms per call, each run:", *(f"{st.median(r['ms']):.1f}" for r in T))
    print("  mean   ms per call, each run:", *(f"{st.mean(r['ms']):.1f}" for r in T))
    print("  max ms, each run:            ", *(f"{max(r['ms']):.0f}" for r in T))
    print("  merge wall s, each run:      ", *(f"{r['wall']:.2f}" for r in T))
    print("  untraced merge wall s:       ", *(f"{r['wall']:.2f}" for r in out[v, False]))
    allms = [x for r in T for x in r["ms"]]
    print(f"  over runs: median of medians {st.median(st.median(r['ms']) for r in T):.1f}, median of means {st.median(st.mean(r['ms']) for r in T):.1f}, median wall {st.median(r['wall'] for r in T):.2f}, p90 of all calls {sorted(allms)[int(.9*len(allms))]:.1f}")
```
