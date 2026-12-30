# Full agent-PR bench: microsoft/vscode

The full `bench/run.sh` over every microsoft/vscode entry of the corpus, which
`bench/runs/20261225T164533Z-agent-prs-19-repos/` left out for lack of time. The Yonk
binary has the same sha256 as in that run, and weave, Mergiraf and git have the same
versions (`build.json`), so the rows can be combined.

| Entries | Number | Yonk | weave | Mergiraf |
|---|--:|---|---|---|
| Landed merges | 18 | finished | finished | finished |
| Pairs | 80 | finished | finished | finished |

Every entry ran, with none skipped. The git baseline is part of each run.

| Tool | Git conflicts | Removed | Added over git | Caught breaks | Flagged by `yonk check` |
|---|--:|--:|--:|--:|--:|
| Yonk | 14 | 8 | 1 | 0 | 1 |
| weave 0.7.1 | 14 | 8 | 6 | 0 | 0 |
| Mergiraf 0.20.0 | 14 | 10 | 1 | 0 | 1 |

All of these are in the pairs: git conflicts no file of the 18 landed merges. A removed
conflict is a count here, not a verdict. Only the files under "What was read" were read by
hand, so there is no `checks.json`.

- `<slug>.bench.json`, `<slug>.meta.json`: Yonk; `@weave` and `@mergiraf`: the rivals.
  `-pairs` is the repo's pairs of agent pull requests.
- `corpus.toml`: the entries that ran. `tools.json`: the driver lines.
- The times in the meta files don't compare the tools' speed.

## What was read

Every file that a tool conflicts and git merges cleanly, and every suspected false clean
merge.

| Merge | File | Tool | Bench | Reading |
|---|---|---|---|---|
| `613fe2ad5a63` | `agentService.ts` | Yonk, Mergiraf | false clean suspect | Real false clean merge, already known: ours removes `AgentSessionRegistry.unregister` (`agentSessionRegistry.ts`), theirs adds a call to it in `agentService.ts`. weave conflicts |
| `67230196c5c9` | `chatAttachmentWidgets.ts` | Yonk | added | False conflict: ours adds a carousel click handler where theirs adds an `ariaLabel` line; git's file keeps both |
| `adf872985085` | `chatListRenderer.ts` | weave | added | False conflict: ours renames the session-created-tool functions, theirs edits sticky-scroll rendering; no old name is left in git's file |
| `adf872985085` | `chatWidget.ts` | weave | added | False conflict: theirs adds 16 lines (sticky-scroll clicks, two options), all in git's file |
| `372085d6b334` | `remoteAgentHostSessionsProvider.test.ts` | weave | added | False conflict: ours extends a mock, theirs replaces one test and adds others |
| `9514169cf14e` | `chatInputWindowService.ts` | weave | added | False conflict: ours restyles the window, theirs changes how its position is stored; no `offsetX` or `maxX` is left |
| `f10dc7e53bb0` | `chatInputWindowService.ts` | weave | added | False conflict: theirs moves the content into a `surface` element, ours changes `overflow`, a height and removes one block |
| `c10eae1fd3d2` | `agentService.test.ts` | weave | added | False conflict: ours adds and edits resume tests, theirs adds one test about Automations |
| `6cbbb9e415d8` | `chatWidget.ts` | Mergiraf | added | False conflict: each side adds different fields at the same place |

"False conflict" means git's text was read and nothing wrong was found; no project was
built or tested.

Driver errors: 0 for weave and Mergiraf. Yonk merges in the bench process, so its files
have no such count. `agent_pairs_replay.py extract` merged every conflicted file a second
time in the full clone, with no mismatch. Against `replay.json` of the 19-repo run, git
conflicts the same 14 files, and each tool leaves the same ones.

## Commands

Yonk was built from source at `961aa46d3f64d098d5ff956f8b651c2f39d0d884` with
`cargo build --release -p yonk --locked`. One repo ran at a time, at `--jobs 2`; the clones
were prepared before the first bench.

```bash
D=bench/runs/agent-prs-19-full-vscode
A=bench/runs/agent_pairs_replay.py
T="--yonk YONK --weave PATH/weave-driver --mergiraf PATH/mergiraf"
python3 -I $A corpus --out CORPUS --only microsoft/vscode
# For R = microsoft/vscode, then microsoft/vscode+pairs:
python3 -I $A prepare --config CORPUS --work WORK --only R
bash bench/run.sh --config CORPUS --only R --filter blob:none --jobs 2 --why \
  --tools git,yonk,weave,mergiraf $T --work WORK --out WORK/out.json --markdown WORK/out.md
python3 -I $A extract --config CORPUS --work WORK --only R $T
python3 -I $A strip WORK

# The tables, offline, from the saved JSON:
python3 -I bench/aggregate.py combine $D/corpus.toml $D out.json out.md --tools git,yonk,weave,mergiraf
python3 -I $A report $D
```
