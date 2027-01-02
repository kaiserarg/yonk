# Token benchmark: does Yonk save agent tokens?

Yes: 35% fewer tokens to resolve the conflicts of 1,500 real merges, 36x fewer to
read one function and 5x fewer to rename one. Small edits cost about the same with
`yonk edit patch`, which also survives indent drift, and the drift radar spends a few
tokens to prevent duplicated code. This page has the method and every number.

`bench/tokens/run.sh` reproduces it: it clones the five repositories of the
[1,500-merge benchmark](../BENCHMARK.md) at the same pinned commits and runs
`bench/tokens/tokens.mjs`, which writes
[`bench/tokens/results.json`](../../bench/tokens/results.json). Everything
after the clone runs offline.

```bash
bench/tokens/run.sh                       # build yonk, clone, measure (~15 min)
bench/tokens/run.sh --items /tmp/items.json   # also every measured item
```

## Method

**Tokenizers.** Every count is a real tokenization, not bytes / 4, with two
tokenizers that ship inside their npm packages: `o200k_base` (js-tiktoken,
the GPT-4o family encoding) and Anthropic's published tokenizer
(`@anthropic-ai/tokenizer`, which matches older Claude models; current Claude
models do not publish theirs). Every ratio below comes out the same with
both, to within a few percent. The tables show `o200k_base`; `results.json` has both.

**What is counted.** The tokens of what crosses the model's context: tool
call arguments as the JSON the model writes (`{"file_path": ..., "old_string":
..., "new_string": ...}` for a search-and-replace `Edit`, `{"command": "yonk
..."}` for Yonk), and tool output as the agent sees it (a file read is
`cat -n` style with line numbers, capped at 2,000 lines like Claude Code's
`Read`; Yonk's output is its agent mode, `YONK_AGENT=1`). Not counted: the
system prompt, the agent's reasoning, the extra turn a conflict costs, and
test reruns. Those are real costs, so the merge numbers are a floor.

**Corpus.** expressjs/express, pallets/flask, chartjs/Chart.js, nestjs/nest
and prometheus/prometheus at the commits in `bench/latest.json`. Reads and
edits use 150 functions and methods per repo (evenly spaced, two lines
or more), 750 in all; context uses up to 40 per repo, 114 in all. Renames use
up to 40 top-level functions per repo that have at least two callers; 113
qualified.

Run of 2026-12-14, Yonk `b7af9d8003` (earlier runs: `7ce5b1105d`, and first
`94120dcbca`).

## 1. Merge conflicts Yonk removes

The newest 300 two-parent merges of each repo are re-merged with
`git merge-tree`; every file it conflicts on is merged again with
`git merge-file` (what an agent sees) and with `yonk merge` (the merge
driver). A conflicted file costs an agent:

- **read**: the conflict hunks with 3 lines of context (a careful agent's
  `git diff`), or the whole conflicted file (a plain `Read`);
- **write**: one search-and-replace per hunk, `old_string` = the hunk with its
  markers, `new_string` = both sides kept.

"Low" is hunks + write, "high" is whole file + write.

| Of 1,500 merges (193 conflicted) | Files | Tokens to resolve (low to high) |
| --- | ---: | ---: |
| Conflicted files with markers | 511 | 4.20M (low) |
| Merged cleanly by Yonk | 203 | 0.93M to 3.01M |
| of which changelogs | 78 | 0.80M to 2.57M |
| of which config (mostly `package.json`) | 79 | 62k to 137k |
| of which source code | 34 | 27k to 150k |
| of which lockfiles and docs | 12 | 41k to 157k |
| Still conflicted with Yonk | 308 | 3.28M with git, 2.73M with Yonk (-17%) |
| **All conflicted files** | 511 | **4.20M with git, 2.73M with Yonk (-35%)** |

What this says:

- Most of the saving is changelogs: an agent resolving a `History.md`
  conflict reads and rewrites a whole release section (median 7,680 tokens a
  file even when it reads only the hunks). Yonk merges those entries without
  the agent.
- Second come `package.json` files (79, up from 2 in the first run), now
  that a dependency or version bumped on both sides takes the higher
  version (`merge.yonk.bumps`). Each is small: a median of 658 tokens.
- On source code the saving per file is small: a median of 273 tokens (hunks
  only) to 3,193 (whole file) for each of the 34 code files. Human-written
  histories rarely produce the adjacent-addition conflicts Yonk removes;
  agent swarms produce more of them, which this replay cannot show.
- Where Yonk still conflicts, its hunks are narrower (per function, not per
  region), so resolving them costs 17% fewer tokens.
- 53 nest merges conflict on `package-lock.json` only because nest marks it
  `-merge` in `.gitattributes`: git leaves the file with no markers, so there
  is nothing to read and these are not counted. (`yonk bench` counts them as
  conflicts, which is why it reports more files removed than the 203 here.)

## 2. Reading one function

| 750 functions (median file 539 lines, function 12 lines) | Median | Total |
| --- | ---: | ---: |
| Read the whole file | 5,793 | 6.33M |
| Read exactly the function's lines | 137 | 206k |
| `yonk show path::name` | 162 | 190k |

`yonk show` costs 3.0% of reading whole files. It saves nothing against an
agent that already knows the line range and reads only those lines: it costs
0.92x of that in total and 25 tokens more at the median. The saving is real
for agents that read whole files to find one function, which is the default
in most harnesses.

`yonk context` (the function, its callers and the tests that reach it)
against reading the function and running `git grep -nw name`, on 114
functions: median 282 against 364 tokens, 15% of the total (a common name
makes `git grep` return thousands of lines).

## 3. Editing one function

The same change both ways: one new line inside each of the 750 functions.

| Request | Median | Total | Drift fails (tabs / indent) |
| --- | ---: | ---: | ---: |
| Search-and-replace, whole function as `old_string` | 254 | 368k | 151 / 473 |
| Search-and-replace, smallest unique snippet | 62 | 52k | |
| `yonk edit replace path::name` with the new function | 161 | 207k | none (no old text) |
| `yonk edit patch path::name --old … --new …`, smallest snippet unique in the function | 62 | 50k | **0 / 0** |

`yonk edit replace` sends the whole new function, so it costs about half of
a whole-function search-and-replace (0.56x) but four times a small targeted
one. `yonk edit patch` is the small targeted edit scoped to one function:
its snippet only has to be unique inside that function, so it matches the
smallest search-and-replace at the median and totals 0.95x of it (0.89x
with Anthropic's tokenizer). In none of the 750 did it land a wrong edit.
**For a small change inside a function, use `yonk edit patch`; use
`yonk edit replace`, insert or delete for whole functions.**

Drift is where search-and-replace fails. When the agent's copy of
`old_string` has leading tabs written as spaces, it fails for 151 of the 750
functions (nearly every Go function, and JS/TS files indented with tabs);
with the shared indent stripped it fails for 473 (most methods). Each
failure costs a retry, a median of 389 tokens (the error, a re-read and the
call again). `yonk edit patch` takes the same drifted copies, old and new
text drifted alike, and lands the exact edit in all 750 cases both ways: it
compares indentation by columns relative to the snippet's first line, and
lines the edit leaves unchanged keep the file's own bytes. (Before that
second rule, 13 Chart.js methods failed both ways: their JSDoc lines are
indented with a tab under two-space indentation, and re-indenting the
unchanged comment lines turned the tab into spaces.) The stripped-indent copy
removes columns, a tab counting 4, as an agent copying rendered text would;
stripping two characters instead would also delete the tab of those JSDoc
lines, and yonk refuses that copy because its relative indentation no
longer matches. How often agents drift is behaviour we have not measured,
so there is no expected-cost number here.

## 4. Renaming a function

113 renames (median 4 sites in 1 file). Yonk is one `yonk refactor rename`
call and its output; the alternatives first find the uses with
`git grep -nw name`.

| Per rename | Median | Total | Yonk vs this |
| --- | ---: | ---: | ---: |
| `yonk refactor rename` | 99 | 12k | |
| grep, then one search-and-replace per changed line | 497 | 395k | 0.03x |
| same, plus reading each touched file first (Claude Code's `Edit` requires it) | 11,590 | 1.92M | 0.006x |
| grep, then one `replace_all` edit per file | 231 | 343k | 0.035x |

The totals have a long tail: a few common names make `git grep` return
thousands of lines. At the median Yonk is about 5x cheaper than per-site
edits, 2.3x cheaper than `replace_all`, and over 100x cheaper when the agent
reads each file before editing it. `replace_all` (or `sed`) is cheap but
blind: in 49 of the 113 renames, `git grep -w` finds more matches of the
name than the real call sites Yonk changed, so it would also rewrite
comments, strings or another symbol with the same name.

## 5. Drift radar: no token savings

The radar's pre-edit hook (`yonk dupes --from-hook`) fires on the agent's
`Write` or `Edit` call, after the model has already spent the tokens writing
the duplicate. On the 40 duplicate functions it warned about (the radar
found 1,536 duplicate groups in the five repos; the benchmark writes a copy
from up to 20 groups per repo), the warning adds a median of 127 tokens to
a write that cost 135, and reusing the existing helper then takes another
edit. **The radar costs tokens; what it buys is less duplicated code and
fewer later conflicts, not cheaper sessions.** (Copies the hook did not warn about are left out: most are class
methods that the benchmark writes as bare text into a new file, which does
not parse as a method. That is a harness artifact.)

## 6. Fixed costs

What Yonk adds to every session, before it saves anything:

| | Tokens | When |
| --- | ---: | --- |
| Claude Code skill description | 76 | every session |
| Claude Code skill body | 2,953 | when the skill is used |
| `AGENTS.md` snippet (Codex and others) | 2,763 | every session |
| MCP tool definitions (9 tools) | 2,797 | every session, if the MCP server is enabled |

At most about 5,600 tokens a session (5,636; up from about 5,400 in the
previous run and 5,000 in the first, as the skill, the `AGENTS.md` snippet
and the tool definitions grew), which is about one whole-file read (median
5,793) avoided by `yonk show`.

## Caveats

- Counts are for two public tokenizers; a current Claude or GPT model may
  count somewhat differently. Ratios are what carry over.
- The merge replay uses human-written histories. Parallel agents conflict in
  different places, mostly by adding code next to each other.
- The agent behaviours (whole-file reads, `old_string` sizes, grep to find
  callers) are modelled, not recorded from agent runs. Real-agent token runs
  are [YonkBench](../YONKBENCH.md)'s job.
- While building this, `yonk refactor --dry-run` printed a whole-file diff
  for one rename in prometheus `promql/engine.go` (3 edits, 8,571 diff lines);
  the real rename changed 3 lines. The benchmark reads the changed lines from
  `git diff` after the real run instead.
