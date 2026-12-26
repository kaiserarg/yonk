# Full agent-PR bench, group b: mlflow, supabase, home-assistant, next.js

The full `bench/run.sh` over four of the 12 repos that
`bench/runs/20261225T164533Z-agent-prs-19-repos/` left out for lack of time. The Yonk
binary has the same sha256 as in that run, and weave, Mergiraf and git have the same
versions (`build.json`), so the rows can be combined.

| Repo | Landed merges | Pairs | Status |
|---|--:|--:|---|
| mlflow/mlflow | 18 | 80 | finished |
| supabase/supabase | 18 | 80 | finished |
| home-assistant/core | 17 | 80 | finished |
| vercel/next.js | 18 | 34 | finished |

All four repos finished: every entry ran, with none skipped, for Yonk, weave and Mergiraf.
The git baseline is part of each of those runs. Only the files under "What was read" were
read by hand, so there is no `checks.json`, and a removed conflict here is a count, not a
verdict.

- `<slug>.bench.json`, `<slug>.meta.json`: Yonk; `@weave` and `@mergiraf`: the rivals.
  `-pairs` is the repo's pairs of agent pull requests.
- `corpus.toml`: the entries that ran. `tools.json`: the driver lines.
- The times in the meta files don't compare the tools' speed.

## What was read

Every file that a tool conflicts and git merges cleanly, and every suspected false clean
merge. Mergiraf adds no conflict. "Caught" is the bench's own label.

| Repo | Merge | File | Tool | Bench | Reading |
|---|---|---|---|---|---|
| mlflow | `20e6e109ed68` | `Reducers.ts` | Yonk, weave | caught | Real break: theirs drops the import of `SEARCH_EXPERIMENTS_API`, ours adds a reducer case that uses it |
| home-assistant | `07e065d73e22` | `helpers/location.py` | Yonk, weave | caught | Real break: ours drops the import of `ATTR_LATITUDE` and `ATTR_LONGITUDE`, theirs adds `get_location`, which uses both |
| home-assistant | `c3505c1e6f20` | `energy/test_sensor.py` | Yonk | caught | Real break: ours drops the imports of `ATTR_UNIT_OF_MEASUREMENT` and `ATTR_STATE_CLASS`, theirs adds a test that uses both |
| supabase | `588874178977` | `pnpm-lock.yaml` | Yonk | added | Real break, though the bench counts it as added: ours moves the catalog's `@supabase/postgrest-js` to 2.101.0, theirs adds it to `blocks/vue` at 2.100.0. Git's clean file resolves `blocks/vue` to 2.100.0, which has no snapshot entry. Yonk conflicts the whole file |
| mlflow | `e8f977d7b09c` | `uv.lock` | Yonk | added | False conflict: git's file is exactly the union of both edits (a `kubernetes` extra; `black` and `blacken-docs` removed). Yonk conflicts the whole file |
| mlflow | `0c64fe41c773` | `package-lock.json` | weave | added | False conflict: each side adds a different workspace package, and git's file is the union |
| mlflow | `a34dba3e6dfb` | `test_handlers.py` | weave | added | False conflict: ours renames two tests, theirs adds others elsewhere |
| mlflow | `37656d33f1f0` | `agent/setup/cli.py` | weave | added | False conflict: ours moves the body of `setup` into `_run_setup`, theirs edits lines that git keeps in the moved body |
| supabase | `abbe698ce8c1`, `af07734461f7`, `b8f7319fc87f` | `database-charts.ts` | weave | added | False conflicts: both sides edit different lines of one large function |
| supabase | `7b3401022e0c` | `ExplorerHomeTab.tsx` | weave | added | False conflict: ours reorders two cards, theirs edits the `onClick` of one |
| supabase | `875c4de870ca` | `telemetry-constants.ts` | weave | added | False conflict: ours renames four interfaces, theirs adds others; no old name is left in git's file |
| home-assistant | `c3505c1e6f20` | `energy/data.py` | weave | added | False conflict: ours adds fixed costs, theirs a heat source, on different lines |
| home-assistant | `8488e96078fd` | `lifx/test_component_light.py` | weave | added | False conflict: ours adds a test case whose arguments still fit theirs' rewritten test |
| home-assistant | `eb9b8d0cc95b` | `AGENTS.md` | weave | added | False conflict: the sides edit different bullets |
| next.js | `7fd599591f40`, `6f6441d10a0f` | `use-overlay-reducer.ts` | weave | added | False conflicts: ours moves the file and edits its import paths, theirs adds one action |
| next.js | `2d316fa3f30e` | `switchyard-route-table.ts` | Mergiraf | false clean suspect | Real false clean merge: both sides add `patternOf`, and Mergiraf's file exports it twice. Git and Yonk conflict; weave keeps one |

"False conflict" means git's text was read and nothing wrong was found; no project was
built or tested.

Driver errors: 0 for weave and Mergiraf in every run. Yonk merges in the bench process, so
its files have no such count.

Against `replay.json` of the 19-repo run, git conflicts the same files (mlflow 41, supabase
29, home-assistant 24, next.js 25), and each tool leaves the same ones.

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
