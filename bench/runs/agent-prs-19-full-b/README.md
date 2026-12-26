# Full agent-PR bench, group b: mlflow, supabase, home-assistant, next.js

The full `bench/run.sh` over four of the 12 repos that
`bench/runs/20261225T164533Z-agent-prs-19-repos/` left out for lack of time. The Yonk
binary has the same sha256 as in that run, and weave, Mergiraf and git have the same
versions (`build.json`), so the rows can be combined.

| Repo | Landed merges | Pairs | Status |
|---|--:|--:|---|
| mlflow/mlflow | 18 | 80 | finished |
| supabase/supabase | 18 | 80 | @supabase@ |
| home-assistant/core | 17 | 80 | @home@ |
| vercel/next.js | 18 | 34 | @next@ |

A repo is here only if every one of its entries ran, with none skipped, for Yonk, weave
and Mergiraf. The git baseline is part of each of those runs. No result was read by hand
for this directory beyond the added conflicts and caught breaks explained in the pull
request, so there is no `checks.json`, and a removed conflict here is a count, not a
verdict.

- `<slug>.bench.json`, `<slug>.meta.json`: Yonk; `@weave` and `@mergiraf`: the rivals.
  `-pairs` is the repo's pairs of agent pull requests.
- `corpus.toml`: the entries that ran. `tools.json`: the driver lines.
- The times in the meta files don't compare the tools' speed.

## Commands

Yonk was built from yonk-internal at `961aa46d3f64d098d5ff956f8b651c2f39d0d884` with
`cargo build --release -p yonk --locked`. One repo ran at a time, at `--jobs 2`; the clones
were prepared together before the first bench.

```bash
D=bench/runs/agent-prs-19-full-b
A=bench/runs/agent_pairs_replay.py
T="--yonk YONK --weave PATH/weave-driver --mergiraf PATH/mergiraf"
python3 -I $A corpus --out CORPUS --only mlflow/mlflow,supabase/supabase,home-assistant/core,vercel/next.js
# For R = each repo, then the same repo with +pairs:
python3 -I $A prepare --config CORPUS --work WORK --only R
bash bench/run.sh --config CORPUS --only R --filter blob:none --jobs 2 --why \
  --tools git,yonk,weave,mergiraf $T --work WORK --out WORK/out.json --markdown WORK/out.md
python3 -I $A extract --config CORPUS --work WORK --only R $T
python3 -I $A strip WORK

# The tables, offline, from the saved JSON:
python3 -I bench/aggregate.py combine $D/corpus.toml $D out.json out.md --tools git,yonk,weave,mergiraf
python3 -I $A report $D
```
