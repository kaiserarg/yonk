# Full agent-PR bench: getsentry/sentry

The full `bench/run.sh` with git, Yonk, weave 0.7.1 and Mergiraf 0.20.0 over every
getsentry/sentry entry of the corpus. The Yonk binary has the same sha256 as in
`bench/runs/20261225T164533Z-agent-prs-19-repos/`, and weave, Mergiraf and git have the
same versions (`build.json`), so the rows can be combined.

Both halves finished for all three tools: 18 landed merges and 80 pairs, none skipped.

| Entries | Tool | Git conflicts | Removed | Added over git | False clean suspects (files) |
|---|---|--:|--:|--:|--:|
| 18 landed merges | yonk | 0 | 0 | 0 | 0 |
| 18 landed merges | weave | 0 | 0 | 0 | 0 |
| 18 landed merges | mergiraf | 0 | 0 | 1 | 0 |
| 80 pairs | yonk | 40 | 11 | 0 | 0 |
| 80 pairs | weave | 40 | 8 | 2 | 0 |
| 80 pairs | mergiraf | 40 | 17 | 0 | 2 |

The counts are of files. Only the files under "What was read" were read by hand, so there
is no `checks.json`, and a removed conflict here is a count, not a verdict.

- `<slug>.bench.json`, `<slug>.meta.json`: Yonk; `@weave` and `@mergiraf`: the rivals.
  `-pairs` is the pairs of agent pull requests.
- `corpus.toml`: the entries that ran. `tools.json`: the driver lines.
- The times in the meta files don't compare the tools' speed: the machine also ran other
  work.

## What was read

Every file that a tool conflicts and git merges cleanly, and every suspected false clean
merge. Yonk adds no conflict and has no suspect.

| Merge | File | Tool | Bench | Reading |
|---|---|---|---|---|
| `1295d732d116` | `relay/config/__init__.py` | Mergiraf | added | False conflict: ours removes one feature from a list, theirs adds another two lines up. Git's file is the one that was committed |
| `126d1ea062f3` | `commandPalette.tsx` | weave | added | False conflict: ours edits the key handler, theirs adds a prefix map elsewhere in the component |
| `1a643008aa6d` | `explorerDrawerContent.tsx` | weave | added | False conflict: ours stores the input draft per run, theirs changes the block props; no name that either side removes is left |
| `461c234fc896` | `per_org/test_calculations.py` | Mergiraf | false clean suspect | Real false clean merge: theirs removes the imports of `get_effective_sample_rate`, `compare_recalibration_factor_with_cache` and `SAMPLING_MODE_DEFAULT`, and Mergiraf keeps tests from ours that use them. Git, Yonk and weave conflict |
| `e8a4ee5da110` | `metricPanel/index.tsx` | Mergiraf | false clean suspect | Real false clean merge: ours removes the import of `STACKED_GRAPH_HEIGHT`, theirs adds a use of it, and Mergiraf's file has the use without the import. Git, Yonk and weave conflict |

"False conflict" means git's text was read and nothing wrong was found; no project was
built or tested.

Driver errors: 0 for weave and Mergiraf in both halves. Yonk merges in the bench process,
so its files have no such count.

Against `replay.json` of the 19-repo run, git conflicts the same 40 files, and each tool
leaves the same ones.

## Commands

Yonk was built from the source of commit `961aa46d3f64d098d5ff956f8b651c2f39d0d884` with
`cargo build --release -p yonk --locked`. One repo ran at a time, at `--jobs 2`; both
clones were prepared before the first bench.

```bash
D=bench/runs/agent-prs-19-full-sentry
A=bench/runs/agent_pairs_replay.py
T="--yonk YONK --weave PATH/weave-driver --mergiraf PATH/mergiraf"
python3 -I $A corpus --out CORPUS --only getsentry/sentry
# For R = getsentry/sentry, then getsentry/sentry+pairs:
python3 -I $A prepare --config CORPUS --work WORK --only R
bash bench/run.sh --config CORPUS --only R --filter blob:none --jobs 2 --why \
  --tools git,yonk,weave,mergiraf $T --work WORK --out WORK/out.json --markdown WORK/out.md
# After both:
python3 -I $A strip WORK
# For each R again:
python3 -I $A extract --config CORPUS --work WORK --only R $T

# The tables, offline, from the saved JSON:
python3 -I bench/aggregate.py combine $D/corpus.toml $D out.json out.md --tools git,yonk,weave,mergiraf
python3 -I $A report $D
```
