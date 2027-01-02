# YonkBench: do parallel agents get more done with Yonk?

YonkBench measures the claim that matters to teams running many coding agents
at once: with Yonk installed, more of the agents' tasks land on `main`, with
fewer conflicts and retries, in less wall time and with fewer tokens. It runs
the same task set twice, once with plain git and once with Yonk, and compares.

Status: the harness runs end to end on 22 task pairs, offline, with a
scripted mock agent, and CI runs that mock run on every change. **No real
result has been published yet.** A real run needs model API keys and is done
by hand, never in CI; with keys set it is one command (see
[Running it](#running-it)). The only table on this page today is the
[mock run](#mock-run-not-a-result), and it is labelled as one.

## What is measured

For each mode (`git`, `yonk`), summed over every task pair:

| Metric | Meaning |
|---|---|
| Tasks merged | Agent branches that landed on `main` (out of all tasks). |
| Conflicts hit | Merges into `main` that stopped with a conflict. |
| Retries | Times a task went back to its agent to resolve a conflict. |
| Merge errors | Merges into `main` that failed with no unmerged files (a hook refused the merge, or git failed before merging). Recorded with git's message (task status `merge_error`), never counted as conflicts, and not retried. Should be 0; anything else is a harness or setup problem to look at. |
| Broken merges | Merges that landed cleanly but left the pair's check (build or tests) failing on `main`. These are counted, never hidden: a clean merge that breaks the code is worse than a conflict. |
| Flagged by yonk check | Landed merges where `yonk check` (run on the merge commit, in both modes) reported a possible semantic break, out of the merges it checked, and how many of the broken merges it flagged. `n/a` when no yonk binary was available. |
| Blocked by merge gate | Optional (`run --score-gate`), `yonk` mode only: clean merges that the merge-check gate `yonk init` installs (the pre-merge-commit hook running `yonk check`) stopped, out of the clean merges tried with it, and how many of the broken merges it stopped. The harness tries each clean merge with the hooks on first, then aborts a blocked one and lands it with `--no-verify` as usual, so every other metric is the same as without the flag. The column only appears when a run scored the gate; `n/a` for `git` mode. |
| Wall time | From the first agent start to the last merge, per pair. Total and median. |
| Tokens | Input (with cache) plus output tokens reported by the agents. `n/a` when the agent does not report usage; unknown is never counted as zero. |

Per pair the report also shows whether the final `main` passes the check.

## Method

Each task pair is one *episode* per mode. The runner
(`bench/yonkbench/yonkbench.py run`):

1. Builds a fresh repository from the pair's base and commits it on `main`.
   In `yonk` mode it first runs `yonk init` (for a real agent,
   `yonk init --agent --harness <harness>`, so the agent gets Yonk's hooks,
   skill and MCP server too) and commits what it installs.
2. Gives each agent its own `git worktree` on branch `agent/<id>`.
3. Starts all agents of the pair at once, each in its worktree, with the task
   prompt plus a short preamble saying other agents work in parallel.
4. Runs a merge queue: as each agent finishes, the runner commits its worktree
   and merges its branch into `main` (`git merge --no-ff`), one at a time, in
   finish order. This is how agent swarms land work in practice.
5. On a conflict it aborts the merge, records the conflicted files, and gives
   the task back to its agent (up to `--max-retries`, default 2): main is
   merged into the agent's worktree and the agent is asked to resolve the
   markers. A task still conflicted after the last retry is not merged.
   A merge that fails without unmerged files is no conflict: it is aborted,
   recorded as a merge error with git's message, and the task is not merged.
6. After every landed merge it runs the pair's `check` command on `main`, so
   a clean merge that breaks the code counts as a broken merge. When a yonk
   binary is available it also runs `yonk check --json HEAD` on the merge
   commit, in both modes, and records its findings with the task
   (`yonk_check`), so a result shows how many broken merges Yonk would have
   flagged before the tests ran.
7. Writes one JSON line per episode (schema 1) to the results file.

Isolation: every episode runs with an empty global git config and no system
config, so a user-wide `yonk setup --global` cannot leak into the git
baseline. Both modes see the same base, prompts, agent, model and retry
budget; only the merge driver (and, for real agents, `yonk init --agent`)
differs.

## Task pairs

A task pair is a directory under `bench/yonkbench/tasks/<id>/`:

```
tasks/<id>/
  pair.json      # the pair, with each agent's canned edits for the mock run
  base/          # the starting repository (or use "repo" below)
  agents/*.sh    # optional: a mock agent as a shell script instead of `edits`
```

`pair.json`:

```jsonc
{
  "id": "py-adjacent-additions",          // must equal the directory name
  "kind": "cooperbench",                  // "cooperbench" pair or "repo" task
  "language": "python",
  "category": "false-conflict",           // optional: what the pair is built to show (below)
  "source": "where the tasks come from",
  "check": "python3 -m unittest discover -q",   // run on main after each merge; null for none
  "repo": {"url": "...", "rev": "<40-hex commit>", "ref": "v1.2.3"},  // optional, instead of base/; ref is a note
  "agents": [
    {"id": "mul", "prompt": "Add mul(a, b) ...", "edits": [
      {"file": "mathx.py", "append": "\n\ndef mul(a, b):\n    return a * b\n"}
    ], "fake_delay": 0.0},
    {"id": "div", "prompt": "Add div(a, b) ...", "fake": "agents/div.sh", "fake_delay": 0.3}
  ],
  "expect": {                              // optional: the mock run's outcome per mode
    "git":  {"tasks_merged": 2, "conflicts": 1, "retries": 1, "broken_merges": 0, "final_check_passed": true},
    "yonk": {"tasks_merged": 2, "conflicts": 0, "retries": 0, "broken_merges": 0, "final_check_passed": true}
  }
}
```

A pair has two or more agents. For the mock agent each agent has either
canned `edits` or a `fake` shell script (run with the agent's worktree as the
working directory); `fake_delay` fixes their finish order on a virtual clock
(the mock agent does not actually sleep). `repo.rev` must be
a full commit id (a tag or branch can move); the runner fetches only that
commit (`git fetch --depth 1`). Canned edits are replayed in order; each names
a relative `file` and one operation:

| Edit | Effect |
|---|---|
| `{"file": f, "write": text}` | Create or overwrite `f`. |
| `{"file": f, "append": text}` | Append to `f` (created if missing). |
| `{"file": f, "replace": old, "with": new}` | Replace every literal `old`; it must occur. |
| `{"file": f, "sub": regex, "with": repl}` | Python `re.sub`, multiline; it must match. |

An edit that no longer applies (its text is gone from the new `main` after a
retry) is an agent error, recorded as such, never a silent no-op. A mock
attempt that fails for a reason outside the task (a `fake` script that exits
non-zero, a write or `git commit` that fails, say on a full disk) fails the
episode with that error instead: a mock run must come out the same every
time, so it is never scored as an agent error. `expect`
pins the mock run's outcome; `run --check-expect` fails when an episode
differs, so a change in Yonk's merge behaviour shows up as a changed row.

`category` is one of:

| Category | The agents' changes | What a correct merge does |
|---|---|---|
| `false-conflict` | Compatible, in different entities of the same file(s) | Lands both; git usually conflicts |
| `same-entity` | Compatible, inside one entity (a function body, a dict, a struct) | Lands both or conflicts; never breaks the check |
| `true-conflict` | Incompatible, on the same line | Conflicts in both modes; a clean merge silently drops one side |
| `semantic-break` | Each correct alone, broken together (rename or signature change vs. a new caller) | Textually clean; only the check catches it |
| `independent` | Different files (control) | Clean in both modes |

The 22 pairs in `bench/yonkbench/tasks/` are small synthetic CooperBench-style
fixtures in four languages that exercise the harness and are the CI mock run.
Each exercises one outcome the harness must record; the set includes pairs
where Yonk does not help (true conflicts, same-function edits, clean merges
for both) and pairs where a clean merge breaks the code:

| Pair | What it exercises |
|---|---|
| `py-adjacent-additions`, `ts-adjacent-additions`, `js-adjacent-additions`, `go-adjacent-additions` | Two functions appended to one module: a false conflict for git. |
| `py-class-methods`, `js-class-methods`, `ts-class-methods`, `go-struct-methods` | Two methods added to one class or type: a false conflict for git. |
| `py-three-agents` | Three agents append to one module: git conflicts on every later merge. |
| `py-imports-with-functions` | Each agent adds an import and a function: git conflicts on both. |
| `py-separate-functions`, `ts-interface-and-function` | Edits far apart in one file: clean in both modes. |
| `py-same-line-conflict`, `js-same-line-conflict`, `ts-same-line-retry`, `go-same-line-retry` | Both agents change one line: a true conflict in both modes, resolved by a retry. |
| `py-dict-entries` | Both agents add an entry to one dict literal: a conflict for git; Yonk merges the dict key by key. |
| `py-docstring-and-body` | One agent documents a function, the other changes its body: a conflict for git; Yonk merges the docstring in before the rewritten `return`. |
| `py-edit-vs-delete` | One agent fixes a function the other deletes: a modify/delete conflict in both modes. |
| `py-rename-vs-new-caller`, `go-rename-vs-new-caller` | A rename in one file and a new caller of the old name in another: both modes merge cleanly, the check catches the break, and so does `yonk check` on the merge commit. |
| `py-signature-vs-new-caller` | A new required parameter and a new caller with the old arity: both modes conflict on the new caller. The mock agent's retry keeps the old call, so the tests break in both modes. |

Checks: Python pairs run `unittest`, JavaScript pairs `node --test`, Go pairs
`go vet` (offline: `GOPROXY=off`, `GOTOOLCHAIN=local`). TypeScript pairs have
no check, so their final check reads `none`.

The task set for a published result must be at least 20 pairs and should mix
CooperBench-style pairs (two features that touch the same files of one small
project) with real repository tasks (pairs of issues from public repositories,
pinned by `repo.url` and `repo.rev`, with the project's test command as
`check`). Pick tasks before running either mode, and report every pair run,
including the ones where Yonk does not help.

## The task set (v1)

`bench/yonkbench/taskset/` is that task set, fixed before any real run: 26 pairs.

- **21 CooperBench-style pairs** with their own small base project, a check
  and scripted fake agents: 10 Python (`python3 -m unittest discover`),
  5 TypeScript (`node --experimental-strip-types --test`, Node 22.6+, no
  `npm install`), 6 Go (`go test ./...`, no dependencies). Every category
  above is covered, in every language for the common ones, and one pair has
  three agents.
- **5 pinned repository tasks**, each two feature requests on the same files
  of a public project at a fixed commit, real agents only (no fake scripts):
  more-itertools v10.8.0 (two pairs, Python), google/uuid v1.6.0,
  google/btree v1.1.3 and hashicorp/golang-lru v2.0.7 (Go). Their checks are
  the projects' own test commands and need only the language toolchain. The
  feature requests were written for YonkBench; they are not the projects'
  issues.
  Every `run` first runs each pinned repo task's check once on its pinned
  commit, before any agent works, and skips (and reports) a pair whose check
  already fails there: that failure would otherwise count against both
  modes as a broken final check. `--no-baseline` turns this off, and the
  `baseline` command runs only these checks. This repository's tests stay
  offline and never run third-party code, so they test the baseline against
  a local repository; the real tasks were run by hand on 2026-12-12 (Go 1.24,
  Python 3.13): four passed as written. hashicorp/golang-lru's
  `go test ./...` failed on the pinned commit in the timing-dependent
  `expirable` package (`ExampleLRU`, "length differs from expected" under
  load), which the task does not touch, so its check is now
  `go vet ./... && go test . ./simplelru`: everything still has to compile,
  and the tests of the packages the agents edit run.

```bash
python3 bench/yonkbench/yonkbench.py baseline --jobs 2   # before the first real run
```

The task-set tests (`python3 -m unittest discover -s bench/yonkbench`) prove each
CooperBench pair is sound before it measures anything: the base passes its
check, each agent alone passes it, the semantic-break pairs fail it when both
land, git's dry run matches the category (conflicts where it should, none on
the control), and Yonk's dry run never lands a broken merge outside the
semantic-break pairs and still conflicts on the true conflicts. Repo tasks
are checked for shape (pinned commit, https URL, a check) and the pinned
fetch is tested offline against a local repository.

`--kind cooperbench` runs only the pairs that have fake agents, so the whole
task set can be dry-run offline:

```bash
python3 bench/yonkbench/yonkbench.py validate --tasks bench/yonkbench/taskset
python3 bench/yonkbench/yonkbench.py run --dry-run --tasks bench/yonkbench/taskset --kind cooperbench --out /tmp/dry.jsonl
```

A dry run says only that the pairs work as built; it is not a result. It
does show which shapes Yonk does not yet merge (for example two imports
added at the same spot of one import block), which is why they are in the
set.

## Heads-up on and off: the interface-change pairs

Yonk's heads-up (epic `yonk-dff.28`) tells a running agent when another agent
changes the contract of a function its code uses. `run --headsup on|off`
measures what that is worth, on 7 pairs in `bench/yonkbench/interface/`
modelled on *Passes Alone, Fails Together*: in each, one agent changes a
shared helper and the other adds a new caller of it, in a new file, so
nothing conflicts and each branch passes the check alone, but both together
fail it.

| Pair | Change | Language |
|---|---|---|
| `py-add-required-arg` | add a required argument | Python |
| `go-add-required-arg` | add a required argument | Go |
| `py-rename-helper` | rename | Python |
| `py-change-return-type` | change a return type | Python |
| `py-remove-field` | remove a dataclass field | Python |
| `go-remove-field` | remove a struct field | Go |
| `ts-make-async` | make a function async | TypeScript |

In `yonk` mode:

- `--headsup on`: heads-up notes reach the agents. For a real agent they come
  through the hooks `yonk init --agent --harness <h>` installs (send after an
  edit, receive on the next turn). Each worktree's `yonk.agent` is set to the
  agent's id, so notes are addressed by agent. For the mock agent the
  harness plays those hooks: before each merge it runs `yonk headsup scan`
  in the agent's worktree (after every mock agent's edits are in, so the
  outcome does not depend on thread timing), then `yonk headsup` to read the
  notes. A mock agent that gets a note from another agent replays the
  `headsup_edits` of its pair to adapt its caller, and pays tokens for
  reading the note and making the edit.
- `--headsup off` (the default): `yonk init --agent` runs as usual and every
  hook that runs `yonk headsup` is then taken out of the agent hook files
  (`.claude/`, `.codex/`, `.cursor/`, `.grok/`, `.gemini/`), so the agents
  get everything else Yonk installs. Nothing is delivered.
- `--headsup off,on` runs both. `git` mode has no heads-up and runs once.

**Hook preflight.** For a real-agent smoke, use `--agent claude --modes yonk
--pair py-rename-helper --tasks bench/yonkbench/interface --headsup on
--require-hooks --jobs 1 --keep` with `run` and a fresh `--out` path.
YonkBench clears inherited `YONK_AGENT_ID` and `YONK_AGENT` so each worktree
supplies its own identity. With heads-up on, real-agent setup rejects untracked
hook configurations and referenced `yonk-headsup.py` scripts. The recorded
`headsup_hooks` is the highest command count across the agent worktrees.
By default zero triggers a warning for real agents. With `--require-hooks`,
any heads-up on episode without installed hooks (including a mock episode)
stops the run before any agent starts.

To confirm delivery, require a positive hook count, at least one delivered
cross-agent note. Self-notes are expected while the renamer’s own callers
still use the old name. Find the note text in the receiving worktree's
Claude transcript under `~/.claude/projects/` as hook additional context.
Check both agents' tool calls for direct use of `yonk headsup` or the MCP
`headsup` tool, since either can account for delivery independently of hooks.

Episodes record `headsup` (`on`, `off`, or null in `git` mode), the notes
queued for and delivered to other agents (`headsup_notes_queued`,
`headsup_notes_delivered`, read from the repository's heads-up queue, so a
real agent's hooks count the same as the mock delivery), notes an agent's
scan addressed to itself (`headsup_self_notes`, not counted as delivered: a
caller on the default branch the agent left unchanged — a fields change
makes none, since any use of the type counts as a use and most use nothing
the change touched), `headsup_hooks` (heads-up hooks left installed, for a
real agent), and per task `headsup_notes` and `headsup_adapted`. When a run
has heads-up on, `report` shows those episodes as their own `yonk+headsup`
row and adds two columns: notes delivered and tokens per task. Reports of
runs without heads-up on look exactly as before. A pair's `expect` can pin
`yonk+headsup` too, including `headsup_notes_delivered` and
`headsup_self_notes`.

```bash
python3 bench/yonkbench/yonkbench.py run --tasks bench/yonkbench/interface \
    --headsup off,on --check-expect --jobs 4 --out /tmp/headsup.jsonl
python3 bench/yonkbench/yonkbench.py report /tmp/headsup.jsonl
```

For the first real-model run, drop `--check-expect` and set a key. With a
real agent, `yonk init --agent` must install the heads-up hooks (their own bead
in epic `yonk-dff.28`). If it installs none, `run` warns that no note can reach the
agent, and on is then the same as off.

The tests prove each interface pair is sound: each agent alone passes the
check, both together fail it, and the caller's `headsup_edits` on top of
both pass it. CI runs the mock run above (`HeadsupMockRun` in
`test_yonkbench.py`): with heads-up on, every pair's note is delivered
through the real `yonk headsup` commands, the caller adapts, and no merge
breaks; with it off, every pair's merge breaks.

## Running it

`run` picks the agent from the environment (`--agent auto`, the default):
`claude` when `ANTHROPIC_API_KEY` is set, else `codex` when `OPENAI_API_KEY`
is set, else the scripted **mock** agent. It prints which agent it chose and
why. `--agent mock` (or `--dry-run`) forces the mock run even with keys set.

The mock run, offline, no API keys, no network (needs `git`, `python3`,
`node` and `go` for the pairs' checks):

```bash
cargo build -p yonk
python3 bench/yonkbench/yonkbench.py validate              # check the pair files
python3 bench/yonkbench/yonkbench.py run --check-expect --jobs 4 --out /tmp/mock.jsonl
python3 bench/yonkbench/yonkbench.py report /tmp/mock.jsonl
python3 -m unittest discover -s bench/yonkbench -q          # the harness tests, mock run included
```

Without `--yonk` or `YONK_BIN` (the test suite and `run` both honour it; `--yonk`
wins), the harness runs the newest
release or debug build under `$CARGO_TARGET_DIR` (when set) or `target/`,
else `yonk` on PATH.

CI runs the last command through `cargo test` (`crates/yonk/tests/yonkbench_mock.rs`),
with the built binary, any API keys removed from the environment and the
yonk-mode tests required, not skipped.

A real run (by hand, with keys; never in CI): export a key and run the same
command. With `ANTHROPIC_API_KEY` set this runs Claude Code on every pair:

```bash
cargo build --release -p yonk
export ANTHROPIC_API_KEY=...                       # or OPENAI_API_KEY for codex
python3 bench/yonkbench/yonkbench.py run --tasks bench/yonkbench/taskset \
    --out results/claude.jsonl --jobs 2 --keep --workdir /tmp/yonkbench
python3 bench/yonkbench/yonkbench.py report results/claude.jsonl
```

Name the agent to run the other one too (`--agent codex --out results/codex.jsonl`),
and `--tasks bench/yonkbench/tasks` for the small CI pairs.

The agent commands are in `AGENT_TEMPLATES` in `yonkbench.py`:

- `claude`: `claude -p {prompt} --output-format json --permission-mode acceptEdits`
  (harness `claude-code`),
- `codex`: `codex exec --json --full-auto {prompt}` (harness `codex`).

Replace them with `--agent-cmd '<command with {prompt}>'`, for example to pin
a model or allow the agent to run tests. Real agents edit files and run
commands: run them in a throwaway machine or container. Agent output and
errors are kept per attempt in `<workdir>/<pair>/<mode>/logs/` with `--keep`.

Results files are JSON lines and are appended to, so a run can be split over
several invocations and reported together.

## Limits

- Token counts are best effort: they come from the agent's own JSON output.
- Wall time includes agent latency and retries, so it varies between runs;
  run each mode more than once on the same task set when comparing it.
- The mock agent cannot read conflict markers, so in a mock run a retry
  replays the canned edit on the new `main`. Mock numbers check the harness
  and the task set; they are not evidence for or against Yonk. Its token
  counts are estimates (about 4 characters per token of prompt and diff),
  shown with a `~` in the report.
- Yonk's merge driver works file by file, so a break across files (the
  rename pair) is caught by the pair's check, in both modes; `yonk check`
  on the merge commit flags it too, and the report counts that.

## Results

No real result yet. The first one, on at least 20 task pairs with a real
agent, will be added here with the exact task set, agent, model, Yonk version
and the raw results file.

### Heads-up smoke (one pair, not a result)

On 2026-12-21, Claude Code (`claude-opus-5-5`) ran against release-built
Yonk 0.0.1 (Rust sources at `5f16b15`, bench at `4ff291f`).

```sh
python3 bench/yonkbench/yonkbench.py run --agent claude --yonk target/release/yonk \
  --modes yonk --pair py-rename-helper --tasks bench/yonkbench/interface \
  --headsup on --require-hooks --jobs 1 --keep \
  --out bench/yonkbench/results/headsup-smoke-claude.jsonl
```

**Cross-agent delivery failed.** The [episode](../bench/yonkbench/results/headsup-smoke-claude.jsonl)
recorded 3 hooks, 0 cross-agent notes queued, 0 delivered and 1 self-note.
Both tasks merged, but the final check flagged two stale uses of `slug` in
`urls.py`.

The only queue entry had `from_agent` and `to_agent` both set to `rename`.
Its transcript (`fa47e62c-7e9d-497d-b125-ca7c7dabd698.jsonl`) showed this
`PreToolUse:Edit` hook output in `additionalContext`:

> agent/rename renamed def slug(s) -> def slugify(s) in text.py; you call it at test_text.py::Slug.test_slug:8

The URLs transcript (`15f4a5bf-ce61-4bd3-8a73-5c8299214dfe.jsonl`) contained
no such context. Claude denied its direct `mcp__yonk__headsup` request.
Neither transcript showed a direct `yonk headsup` shell command.

The self-note was expected because the renamer had yet to update its test.
Sender-only scans missed the late caller because `urls.py` appeared after
the scan of `text.py` and the next edit scanned only `test_text.py`.
The receiver now checks its own edited callers for incoming changes.
A successful rerun needs a positive hook count and a delivered cross-agent note.

#### Rerun (2026-12-21, one pair, not a result)

Claude Code 2.1.353 (`claude-opus-5-5`) ran against release-built Yonk
0.0.1 at `e47fc19` (same checkout for Rust and bench, last harness change
`4996115`). The retained workdir was `/tmp/yonkbench-bv72u3u1`.

```sh
python3 bench/yonkbench/yonkbench.py run --agent claude --yonk target/release/yonk \
  --modes yonk --pair py-rename-helper --tasks bench/yonkbench/interface \
  --headsup on --require-hooks --jobs 1 --keep \
  --out bench/yonkbench/results/headsup-smoke-claude-rerun.jsonl
```

**The hook delivered the rename to `urls`.** The [rerun episode](../bench/yonkbench/results/headsup-smoke-claude-rerun.jsonl)
recorded 3 hooks, 1 cross-agent note queued and delivered, and 1 self-note.
The delivered queue entry named `agent/rename` as the source branch and
`urls` as the recipient. The sender ID check failed because `from_agent`
held the absolute path ending in `wt-rename` instead of `rename`.

After creating `urls.py`, the URLs agent received this `additionalContext`
on `PreToolUse:Write` for `test_urls.py` in `3faf649d-7e03-49df-9680-f6f0089ac3ab.jsonl`:

> agent/rename renamed def slug(s) -> def slugify(s) in text.py; you call it at urls.py::post_url:5

Claude denied the earlier `mcp__yonk__headsup` request. Neither that
transcript nor the renamer's (`986e2fcc-5f78-4732-930a-4d690427afa2.jsonl`)
showed a `yonk headsup` shell command. The URLs agent then changed both
the import and call to `slugify`. This edit is visible in the transcript
even though the harness's scripted adaptation counter (`headsup_adapted`)
stayed at 0. Both tasks merged and `final_check_passed` was true.

### Mock run (not a result)

**This is a mock run.** A scripted mock agent replayed the canned edits of the
22 shipped pairs, with no model and no API key. It shows that the harness runs
end to end and what the report looks like; the numbers say nothing about how
real agents fare. Tokens are estimates; wall time is mostly the mock agents'
fixed `fake_delay`, which the mock slept for when this run was taken (it now
orders on a virtual clock instead, so a fresh mock run is faster). Yonk 0.0.1 (debug build), raw episodes in
[`bench/yonkbench/results/mock-run.jsonl`](../bench/yonkbench/results/mock-run.jsonl).

> MOCK RUN (DRY RUN): a scripted mock agent replayed canned edits, with no model and no API key. Token counts are estimates (about 4 characters per token). This checks the harness and the task set; it is not a YonkBench result.

| Mode | Pairs | Tasks merged | Conflicts hit | Retries | Broken merges | Wall time (s, total / median) | Tokens | Flagged by yonk check | Merge errors |
|---|---|---|---|---|---|---|---|---|---|
| git | 22 | 45 / 45 | 20 | 20 | 3 | 24.0 / 1.1 | ~12,639 (22 episodes) | 2 / 45 (2 broken) | 0 |
| yonk | 22 | 45 / 45 | 5 | 5 | 3 | 17.2 / 0.7 | ~9,291 (22 episodes) | 3 / 45 (3 broken) | 0 |

| Pair | Mode | Merged | Conflicts | Retries | Broken merges | Final check | Wall (s) | Flagged by yonk check | Merge errors |
|---|---|---|---|---|---|---|---|---|---|
| go-adjacent-additions | git | 2 / 2 | 1 | 1 | 0 | pass | 1.21 | 0 / 2 (0 broken) | 0 |
| go-adjacent-additions | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.759 | 0 / 2 (0 broken) | 0 |
| go-rename-vs-new-caller | git | 2 / 2 | 0 | 0 | 1 | FAIL | 0.654 | 1 / 2 (1 broken) | 0 |
| go-rename-vs-new-caller | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.721 | 1 / 2 (1 broken) | 0 |
| go-same-line-retry | git | 2 / 2 | 1 | 1 | 0 | pass | 1.182 | 0 / 2 (0 broken) | 0 |
| go-same-line-retry | yonk | 2 / 2 | 1 | 1 | 0 | pass | 1.322 | 0 / 2 (0 broken) | 0 |
| go-struct-methods | git | 2 / 2 | 1 | 1 | 0 | pass | 1.233 | 0 / 2 (0 broken) | 0 |
| go-struct-methods | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.722 | 0 / 2 (0 broken) | 0 |
| js-adjacent-additions | git | 2 / 2 | 1 | 1 | 0 | pass | 1.22 | 0 / 2 (0 broken) | 0 |
| js-adjacent-additions | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.706 | 0 / 2 (0 broken) | 0 |
| js-class-methods | git | 2 / 2 | 1 | 1 | 0 | pass | 1.23 | 0 / 2 (0 broken) | 0 |
| js-class-methods | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.722 | 0 / 2 (0 broken) | 0 |
| js-same-line-conflict | git | 2 / 2 | 1 | 1 | 0 | pass | 1.188 | 0 / 2 (0 broken) | 0 |
| js-same-line-conflict | yonk | 2 / 2 | 1 | 1 | 0 | pass | 1.241 | 0 / 2 (0 broken) | 0 |
| py-adjacent-additions | git | 2 / 2 | 1 | 1 | 0 | pass | 0.768 | 0 / 2 (0 broken) | 0 |
| py-adjacent-additions | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.474 | 0 / 2 (0 broken) | 0 |
| py-class-methods | git | 2 / 2 | 1 | 1 | 0 | pass | 1.143 | 0 / 2 (0 broken) | 0 |
| py-class-methods | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.66 | 0 / 2 (0 broken) | 0 |
| py-dict-entries | git | 2 / 2 | 1 | 1 | 0 | pass | 1.144 | 0 / 2 (0 broken) | 0 |
| py-dict-entries | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.665 | 0 / 2 (0 broken) | 0 |
| py-docstring-and-body | git | 2 / 2 | 1 | 1 | 0 | pass | 1.137 | 0 / 2 (0 broken) | 0 |
| py-docstring-and-body | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.659 | 0 / 2 (0 broken) | 0 |
| py-edit-vs-delete | git | 2 / 2 | 1 | 1 | 0 | pass | 1.14 | 0 / 2 (0 broken) | 0 |
| py-edit-vs-delete | yonk | 2 / 2 | 1 | 1 | 0 | pass | 1.209 | 0 / 2 (0 broken) | 0 |
| py-imports-with-functions | git | 2 / 2 | 1 | 1 | 0 | pass | 1.15 | 0 / 2 (0 broken) | 0 |
| py-imports-with-functions | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.669 | 0 / 2 (0 broken) | 0 |
| py-rename-vs-new-caller | git | 2 / 2 | 0 | 0 | 1 | FAIL | 0.416 | 1 / 2 (1 broken) | 0 |
| py-rename-vs-new-caller | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.468 | 1 / 2 (1 broken) | 0 |
| py-same-line-conflict | git | 2 / 2 | 1 | 1 | 0 | pass | 0.812 | 0 / 2 (0 broken) | 0 |
| py-same-line-conflict | yonk | 2 / 2 | 1 | 1 | 0 | pass | 0.894 | 0 / 2 (0 broken) | 0 |
| py-separate-functions | git | 2 / 2 | 0 | 0 | 0 | pass | 0.627 | 0 / 2 (0 broken) | 0 |
| py-separate-functions | yonk | 2 / 2 | 0 | 0 | 0 | pass | 0.674 | 0 / 2 (0 broken) | 0 |
| py-signature-vs-new-caller | git | 2 / 2 | 1 | 1 | 1 | FAIL | 1.151 | 0 / 2 (0 broken) | 0 |
| py-signature-vs-new-caller | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.678 | 1 / 2 (1 broken) | 0 |
| py-three-agents | git | 3 / 3 | 3 | 3 | 0 | pass | 3.2 | 0 / 3 (0 broken) | 0 |
| py-three-agents | yonk | 3 / 3 | 0 | 0 | 0 | pass | 1.164 | 0 / 3 (0 broken) | 0 |
| ts-adjacent-additions | git | 2 / 2 | 1 | 1 | 0 | none | 0.695 | 0 / 2 (0 broken) | 0 |
| ts-adjacent-additions | yonk | 2 / 2 | 0 | 0 | 0 | none | 0.405 | 0 / 2 (0 broken) | 0 |
| ts-class-methods | git | 2 / 2 | 1 | 1 | 0 | none | 1.095 | 0 / 2 (0 broken) | 0 |
| ts-class-methods | yonk | 2 / 2 | 0 | 0 | 0 | none | 0.596 | 0 / 2 (0 broken) | 0 |
| ts-interface-and-function | git | 2 / 2 | 0 | 0 | 0 | none | 0.55 | 0 / 2 (0 broken) | 0 |
| ts-interface-and-function | yonk | 2 / 2 | 0 | 0 | 0 | none | 0.605 | 0 / 2 (0 broken) | 0 |
| ts-same-line-retry | git | 2 / 2 | 1 | 1 | 0 | none | 1.088 | 0 / 2 (0 broken) | 0 |
| ts-same-line-retry | yonk | 2 / 2 | 1 | 1 | 0 | none | 1.154 | 0 / 2 (0 broken) | 0 |

What the mock run shows about the task set: Yonk removes the 13 false
conflicts (adjacent additions, methods, imports, three agents) plus the dict
pair (it merges top-level dict literals key by key) and the docstring pair
(the docstring goes in before the rewritten `return`, a provable order), and
keeps the 5 true ones (same line, modify/delete). The three broken merges land
in both modes; `yonk check` flags the two cross-file renames in both modes,
and the arity change in `py-signature-vs-new-caller` only on Yonk's clean
merge (after git's retry the agent's branch already holds `main`, so the
landing merge has no two-sided change left to check). Since then Yonk leaves a
conflict in that pair too, so its row above is out of date.

### Heads-up mock run (not a result)

**This is a mock run.** The scripted mock agent ran the 7 interface-change
pairs in `git` mode and in `yonk` mode with heads-up off and on. It shows
that notes are delivered end to end, through the real `yonk headsup scan`
and `yonk headsup`, and what the report looks like. The mock adapts to every
note it gets, and a real agent may not. The mock also does no rework after a
broken merge, so its token column counts only the cost of reading the note
and adapting, not what the note saves. The numbers say nothing about how real
agents fare. Yonk 0.0.1 (debug build); raw episodes are in
[`bench/yonkbench/results/headsup-mock-run.jsonl`](../bench/yonkbench/results/headsup-mock-run.jsonl).

> MOCK RUN (DRY RUN): a scripted mock agent replayed canned edits, with no model and no API key. Token counts are estimates (about 4 characters per token). This checks the harness and the task set; it is not a YonkBench result.

| Mode | Pairs | Tasks merged | Conflicts hit | Retries | Broken merges | Wall time (s, total / median) | Tokens | Flagged by yonk check | Merge errors | Heads-up notes delivered | Tokens / task |
|---|---|---|---|---|---|---|---|---|---|---|---|
| git | 7 | 14 / 14 | 0 | 0 | 7 | 0.8 / 0.1 | ~3,521 (7 episodes) | 5 / 14 (5 broken) | 0 | n/a | ~252 |
| yonk | 7 | 14 / 14 | 0 | 0 | 7 | 0.9 / 0.1 | ~3,521 (7 episodes) | 5 / 14 (5 broken) | 0 | 0 | ~252 |
| yonk+headsup | 7 | 14 / 14 | 0 | 0 | 0 | 1.4 / 0.1 | ~4,792 (7 episodes) | 0 / 14 (0 broken) | 0 | 9 | ~342 |

| Pair | Mode | Merged | Conflicts | Retries | Broken merges | Final check | Wall (s) | Flagged by yonk check | Merge errors | Heads-up notes delivered | Tokens / task |
|---|---|---|---|---|---|---|---|---|---|---|---|
| go-add-required-arg | git | 2 / 2 | 0 | 0 | 1 | FAIL | 0.181 | 1 / 2 (1 broken) | 0 | n/a | ~274 |
| go-add-required-arg | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.223 | 1 / 2 (1 broken) | 0 | 0 | ~274 |
| go-add-required-arg | yonk+headsup | 2 / 2 | 0 | 0 | 0 | pass | 0.363 | 0 / 2 (0 broken) | 0 | 1 | ~350 |
| go-remove-field | git | 2 / 2 | 0 | 0 | 1 | FAIL | 0.183 | 1 / 2 (1 broken) | 0 | n/a | ~222 |
| go-remove-field | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.2 | 1 / 2 (1 broken) | 0 | 0 | ~222 |
| go-remove-field | yonk+headsup | 2 / 2 | 0 | 0 | 0 | pass | 0.318 | 0 / 2 (0 broken) | 0 | 2 | ~314 |
| py-add-required-arg | git | 2 / 2 | 0 | 0 | 1 | FAIL | 0.067 | 1 / 2 (1 broken) | 0 | n/a | ~230 |
| py-add-required-arg | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.091 | 1 / 2 (1 broken) | 0 | 0 | ~230 |
| py-add-required-arg | yonk+headsup | 2 / 2 | 0 | 0 | 0 | pass | 0.125 | 0 / 2 (0 broken) | 0 | 1 | ~307 |
| py-change-return-type | git | 2 / 2 | 0 | 0 | 1 | FAIL | 0.064 | 0 / 2 (0 broken) | 0 | n/a | ~282 |
| py-change-return-type | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.075 | 0 / 2 (0 broken) | 0 | 0 | ~282 |
| py-change-return-type | yonk+headsup | 2 / 2 | 0 | 0 | 0 | pass | 0.117 | 0 / 2 (0 broken) | 0 | 1 | ~364 |
| py-remove-field | git | 2 / 2 | 0 | 0 | 1 | FAIL | 0.059 | 1 / 2 (1 broken) | 0 | n/a | ~204 |
| py-remove-field | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.073 | 1 / 2 (1 broken) | 0 | 0 | ~204 |
| py-remove-field | yonk+headsup | 2 / 2 | 0 | 0 | 0 | pass | 0.116 | 0 / 2 (0 broken) | 0 | 2 | ~285 |
| py-rename-helper | git | 2 / 2 | 0 | 0 | 1 | FAIL | 0.056 | 1 / 2 (1 broken) | 0 | n/a | ~260 |
| py-rename-helper | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.074 | 1 / 2 (1 broken) | 0 | 0 | ~260 |
| py-rename-helper | yonk+headsup | 2 / 2 | 0 | 0 | 0 | pass | 0.114 | 0 / 2 (0 broken) | 0 | 1 | ~340 |
| ts-make-async | git | 2 / 2 | 0 | 0 | 1 | FAIL | 0.144 | 0 / 2 (0 broken) | 0 | n/a | ~288 |
| ts-make-async | yonk | 2 / 2 | 0 | 0 | 1 | FAIL | 0.17 | 0 / 2 (0 broken) | 0 | 0 | ~288 |
| ts-make-async | yonk+headsup | 2 / 2 | 0 | 0 | 0 | pass | 0.203 | 0 / 2 (0 broken) | 0 | 1 | ~436 |

The recorded mock run above predates field filtering.

`go-remove-field` now delivers one note. Only `Describe` reads `Note`, and
the test builds `Order{ID: 7}` by key. `py-remove-field` still delivers two
notes because its test constructs `User` positionally. Neither field change
queues a self note.
