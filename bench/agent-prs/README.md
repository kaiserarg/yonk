# Agent-PR benchmark corpus

Merges of pull requests written by coding agents (OpenAI Codex, GitHub Copilot
coding agent, Claude Code, Devin, Cursor), for the head-to-head benchmark
(yonk-slg.7). Agent merges differ from human ones (AgenticFlict reports that
27.7% of agent PRs conflict), so they get their own corpus next to the
human-merge one.

| File | What it is |
| --- | --- |
| `corpus.toml` | The corpus: 305 merges from 17 public repos (`[[merge]]`) and 1049 pairs of PRs that were open together (`[[pair]]`), pinned by sha. References only, no file contents. |
| `git_conflicts.toml` | The 5 merges plain git leaves conflicted, with their PR stacks. They count towards the caps on pairs. |
| `repos.toml` | The repos scanned, each with its main language and a per-repo cap. |
| `collect.py` | Regenerates `corpus.toml`. Never run by the benchmark. |
| `exclude.toml` | PRs `collect.py` always leaves out, each with a reason. |
| `fixtures/pair_prs.json` | Hand-written PR records and the pairs the rule must pick from them. |
| `fixtures/api_pulls.json` | Pull-request objects in the shape `GET /repos/{o}/{r}/pulls` returns, used by the offline tests. |
| `test_collect.py` | `python3 -m unittest` (run it from this folder). No network access needed. |

Current mix of the merges: TS 108, JS 18, Python 107, Go 72; Claude Code 128, Cursor 71,
Copilot 69, Codex 29, Devin 8; 75 real merge commits and 230 squash merges.

## Conflicted files per repo and agent

Files that plain git leaves conflicted, printed by `python3 bench/agent-prs/collect.py --stats`:

| Repo | Merges | Their conflicted files | Pairs | Pairs that conflict | Their conflicted files | All conflicted files | Share |
| --- | --: | --: | --: | --: | --: | --: | --: |
| airbytehq/airbyte | 0 | 0 | 41 | 31 | 60 | 60 | 12.2% |
| temporalio/temporal | 18 | 0 | 80 | 24 | 56 | 56 | 11.4% |
| calcom/cal.com | 0 | 0 | 80 | 27 | 51 | 51 | 10.3% |
| grafana/grafana | 18 | 7 | 80 | 16 | 40 | 47 | 9.5% |
| mlflow/mlflow | 18 | 0 | 80 | 22 | 41 | 41 | 8.3% |
| getsentry/sentry | 18 | 0 | 80 | 24 | 40 | 40 | 8.1% |
| BerriAI/litellm | 18 | 0 | 80 | 14 | 32 | 32 | 6.5% |
| supabase/supabase | 18 | 0 | 80 | 14 | 29 | 29 | 5.9% |
| vercel/next.js | 18 | 19 | 34 | 6 | 6 | 25 | 5.1% |
| home-assistant/core | 17 | 0 | 80 | 16 | 24 | 24 | 4.9% |
| microsoft/vscode-pull-request-github | 18 | 0 | 80 | 12 | 23 | 23 | 4.7% |
| microsoft/typescript-go | 18 | 0 | 80 | 15 | 21 | 21 | 4.3% |
| anthropics/claude-code-action | 18 | 0 | 35 | 11 | 15 | 15 | 3.0% |
| microsoft/vscode | 18 | 0 | 80 | 13 | 14 | 14 | 2.8% |
| cline/cline | 18 | 0 | 15 | 4 | 5 | 5 | 1.0% |
| continuedev/continue | 18 | 0 | 9 | 3 | 4 | 4 | 0.8% |
| langchain-ai/langgraph | 18 | 0 | 4 | 3 | 4 | 4 | 0.8% |
| apache/airflow | 18 | 0 | 28 | 1 | 2 | 2 | 0.4% |
| prometheus/prometheus | 18 | 0 | 3 | 0 | 0 | 0 | 0.0% |
| **Total** | 305 | 26 | 1049 | 256 | 467 | 493 | 100% |

| Agent | Merges | Their conflicted files | Pairs | Pairs that conflict | Their conflicted files | All conflicted files | Share |
| --- | --: | --: | --: | --: | --: | --: | --: |
| claude-code | 128 | 26 | 595 | 137 | 250 | 276 | 56.0% |
| devin | 8 | 0 | 197 | 69 | 139 | 139 | 28.2% |
| copilot | 69 | 0 | 280 | 54 | 90 | 90 | 18.3% |
| cursor | 71 | 0 | 83 | 24 | 43 | 43 | 8.7% |
| codex | 29 | 0 | 10 | 5 | 7 | 7 | 1.4% |

A pair counts once for each agent in it, so the agent rows add up to more than
the total. Of the 467 files the pairs leave conflicted, 307 are code, and both
PRs of the pair changed 290. The other 177 conflict with what else landed on the
target branch between the two PRs' bases.

## Entry format

```toml
[[merge]]
repo = "prometheus/prometheus"
lang = "go"                  # main language of the repo (from repos.toml)
agent = "claude-code"        # codex | copilot | claude-code | devin | cursor
kind = "merge"               # "merge" or "squash", see below
pr = 1234
merge = "<40-hex sha>"       # its tree is the expected merge result
parents = ["<ours>", "<theirs>"]  # target branch, PR side
base = "<40-hex sha>"        # merge-base of the two parents
signal = "branch:codex/..."  # the evidence the PR was agent-written
```

- **`kind = "merge"`**: a real two-parent merge commit
  (`Merge pull request #N from owner/branch`). `parents` are its own parents.
- **`kind = "squash"`**: a squash merge (`Subject (#N)`, one parent). `parents`
  are the squash commit's parent (the target branch at merge time) and the PR
  head from `refs/pull/N/head`. GitHub computed the squash tree by merging
  those two, so the squash tree is the expected result in the same way.
  Spot checks with `git merge-tree` reproduce the recorded tree exactly.

Every entry is a real three-way merge: entries where the base equals one of the
parents (a fast-forward) are dropped. To run an entry, fetch `merge` and both
parents from `https://github.com/<repo>.git` (a PR head comes with
`git fetch origin refs/pull/<pr>/head`). The benchmark can recompute `base`
with `git merge-base`.

Backports recorded as squash merges are dropped too. There the PR head sits
on another branch far ahead of the target (home-assistant/core #191783: a
`dev` head 5,016 files ahead, while the squash tree is ours plus 3 files), so
the squash tree is not the merge of the two parents and every clean merge
"differs from the human". `collect.py` drops a squash entry when the PR side
has at least 50 commits since the base, changed at least 100 files, and
changed at least 10 times as many files as the squash commit applied to the
target branch (`is_backport`). Only entries past the commit-count check read
trees, so the commit-only clone fetches few of them. Anything the heuristic
misses goes in `exclude.toml` (`[[exclude]]` with `repo`, `pr` and `reason`;
`--exclude PATH` reads another list).

On 2026-12-20, all 230 pinned squash entries passed the audit. Only the
already excluded home-assistant/core #191783 triggered the heuristic when
checked separately (5,080 paths versus 3 with rename detection disabled).
To repeat the pinned audit from the repository root, run

```sh
python3 bench/agent-prs/collect.py --check-backports --cache "${TMPDIR:-/tmp}/yonk-agent-prs"
```

The audit reads every squash diff in `--out`, including short histories,
and writes TSV to stdout. It exits 1 for any unknown result or unexcluded
backport. A `near` match (at least 50 PR-side paths and a ratio of at least
5 to 1) is for manual review only.

`bench/run.sh --corpus` does all of that: it clones each repo, fetches the
merges and PR heads the clone lacks, and replays exactly the listed merges
with `yonk bench --merges` (bead yonk-m0fk). Add `--prune` to keep one clone
on disk at a time.

Full clones of the largest repos (vscode, next.js, home-assistant, sentry) need
more disk than a typical runner or laptop has. On a small disk, add
`--filter blob:none` for a blobless partial clone:

```bash
bash bench/run.sh --corpus --prune --filter blob:none
```

A blobless clone keeps the whole history, so merge bases still resolve, and
fetches file contents only when a replay reads them (home-assistant, the
largest, peaked at about 6.5 GB this way). The catch: `yonk bench` then
reaches the network through git's lazy fetch, so the replay is no longer
offline. Leave `--filter` out when you have the disk.

## Pairs

A `[[merge]]` entry almost never conflicts, because its author had already
updated the PR. A `[[pair]]` shows what two parallel agents did to each other
before anyone cleaned up: two agent PRs of one repo, open at the same time,
replayed as a merge of one into the other.

```toml
[[pair]]
repo = "owner/name"
lang = "go"
kind = "pair"
prs = [101, 99]                   # merged first, merged second; the lists below follow this order
agents = ["codex", "cursor"]
parents = ["<ours>", "<theirs>"]  # head of the first PR, the second one's branch before it took the first in
base = "<40-hex sha>"             # their merge-base, the older of `bases`
bases = ["<sha>", "<sha>"]        # where each PR left the target branch
signals = ["...", "..."]          # the evidence each PR was agent-written
stacks = ["owner/name#101", "owner/name#99"]
git_conflicts = 2                 # files plain git leaves conflicted
code_conflicts = 1                # the code files among them
shared_conflicts = 2              # those both PRs changed
```

**No human ever made this merge**, so a pair has no `merge` key and must never
be scored as matching (or differing from) a human. Score it by whether the
result parses, by `yonk check`, and by hand review. Tools that read only
`[[merge]]` do not see pairs.

### How pairs are picked

The candidates are the merged agent PRs that git mode finds (rules below) in
every repo of `repos.toml`, merged from `--since` up to `--until`, minus
`exclude.toml`, backports, and PRs of more than 100 commits (integration
branches that carry other PRs, not one agent's work). Two of them make a pair when all of this holds:

1. **Open at the same time.** The PR that merged first is taken at its head. The
   other is taken as its branch stood before it took the first one in: its
   newest commit whose base on the target branch is older than the first PR's
   merge. That is the head, or the commit before one of its "merge main into
   my branch" commits. Work on it must have begun before the first PR merged.
2. **Nearby bases.** Their bases are at most 7 days apart, and the merge-base
   of the two is the older base, so both PRs aim at the same branch.
3. **Overlap.** They changed at least one file in common.
4. **Different stacks.** PRs that share a commit (same sha, or same author,
   author time and subject, which survive a rebase) are one stack.

The pairs that pass are ordered by `sha256("repo#low#high")`, each PR is used at
most twice, and each repo keeps the first 80 that fit the caps. Pairs without a
conflict stay in: they show the conflicts a tool adds.

**No merge tool runs during selection**, Yonk included. Only plain git does, to
count conflicted files for the caps. The rule was changed while looking at those
counts, before any tool had run on a pair:

- A first version used the final head of both PRs and gave almost no conflicts,
  since GitHub had already merged the second head on top of the first.
- PRs aimed at diverged branches conflicted over the branches' own differences,
  so the merge-base must be the older of the two bases.
- PRs of more than 100 commits turned out to be integration branches.
- calcom/cal.com and airbytehq/airbyte were added to `repos.toml` for their many
  Devin PRs, before their conflicts were counted.

### Caps

No repo may hold more than 15% of the conflicted files and no PR stack more than
5%, the old merges included. The caps are fixed at the start, as shares of a
target of 400 files: 60 per repo and 20 per stack. The target is 400 and not 200
because one next.js stack already in the corpus (#102103, #102113, #102278) has
19 conflicted files, which is under 5% only from 380 up. A run that ends below
400 writes nothing.

A pair that would pass a cap is skipped and the walk goes on. So a pair with more
than 20 conflicted files is never in the corpus, and very large collisions are
missing from it.

### Limits

- "Open" is inferred from commit dates (first author date, base, merge). Git
  does not record when a PR was opened.
- A rebase or force-push leaves no older state behind, so a PR that was rebased
  over the first one gives no pair. Repos whose agents rebase are thin here.
- PRs that were closed unmerged are not considered, although some of them were
  closed because of a conflict.

### Regenerating the pairs

```bash
python3 bench/agent-prs/collect.py --pairs --since 2025-01-01 --until 2026-12-20 \
    --cache /tmp/yonk-agent-prs
```

This keeps every `[[merge]]` entry as it is and replaces the pairs. It needs
about 6 minutes and 3 GB (partial clones without file contents, in `blobless/` under the cache)
and no GitHub API. `--until` is fixed so that later PRs do not change the
result. The other modes keep the pairs untouched. The counts come from git
2.43 without user config or `.gitattributes`; another git version may count
differently.

## Selection rules

A merged PR counts as agent-written when one of these holds. The rules are
narrow on purpose: a human PR in the corpus does more harm than a missed agent PR.

1. **PR author** (API mode): a bot login `copilot-swe-agent[bot]`,
   `devin-ai-integration[bot]`, `chatgpt-codex-connector[bot]`, `claude[bot]`,
   `cursor[bot]`, or the Copilot coding agent's `Copilot` account (type `Bot`).
   A *user* account with one of those names does not count.
2. **Head branch** starts with an agent's own prefix: `copilot/`, `codex/`,
   `claude/`, `devin/`, `cursor/`. Only the first path segment counts, so
   `copilot-chat-fix` or `joh/copilot/x` (a human working on Copilot) does not.
   In git mode the branch is read from the merge commit subject.
3. **Commit author email** of the squash commit (squash commits take the PR
   author): `198982749+Copilot@users.noreply.github.com` (Copilot coding agent),
   `...+devin-ai-integration[bot]@...`, `...+chatgpt-codex-connector[bot]@...`,
   `...+claude[bot]@...`, `cursoragent@cursor.com`.
4. **Message or PR body markers**: `Co-authored-by: ... <noreply@anthropic.com>`
   or `Generated with [Claude Code]` (Claude Code), `Co-authored-by: Codex
   <noreply@openai.com>` or a `chatgpt.com/codex/tasks/` link (Codex),
   `cursoragent@cursor.com` (Cursor), `devin-ai-integration` or an
   `app.devin.ai/sessions/` link (Devin), and the Copilot coding agent's email.
   For real merge commits, the first 50 commits on the PR side are checked too.

Not counted: `175728472+Copilot` (Copilot code-review suggestions and Autofix,
which a human accepted into their own PR), dependabot or renovate, and PRs that
only *mention* an agent.

Per repo, real merge commits come first (their parents are exact), then
candidates are taken round-robin across agents, newest first, up to the
repo's `limit`, so rare agents are not crowded out by the common one.

## Regenerating

```bash
# Git only, no GitHub API: commit-only clones (--filter=tree:0) of every repo.
python3 bench/agent-prs/collect.py --cache /tmp/yonk-agent-prs

# By hand, with the REST API (lists the newest closed PRs and classifies them).
# This REWRITES corpus.toml from API candidates alone: do not use it to grow the corpus.
GITHUB_TOKEN=... python3 bench/agent-prs/collect.py --source api --pages 5

# Grow Codex and Devin without touching existing entries (needs GITHUB_TOKEN;
# search allows 30 requests a minute, the script paces itself):
GITHUB_TOKEN=... python3 bench/agent-prs/collect.py --source api --append \
    --agents codex,devin --pages 3 [--add-limit 10]
```

`--append` loads the current `corpus.toml` and keeps every entry unchanged and in
order. New entries go after them, only when both `(repo, pr)` and `(repo, merge)`
are new, at most `--add-limit` (default 10) per repo, and never for a PR in
`exclude.toml`. The file is written to `corpus.toml.tmp` and renamed, so a crash
leaves no partial corpus. A repo whose API calls fail (403, 422, timeout) is
reported and skipped. Rate limits are waited out (`Retry-After`, or until
`X-RateLimit-Reset`, capped at 2 minutes); a plain 403 is not retried.

With `--append`, candidates come from issue search, one query per qualifier:

| Agent | Queries (`repo:<r> is:pr is:merged` plus) |
| --- | --- |
| Codex | `author:app/chatgpt-codex-connector`, `head:codex`, `"chatgpt.com/codex/tasks"` |
| Devin | `author:app/devin-ai-integration`, `head:devin`, `"app.devin.ai/sessions"` |

Search is fuzzy, so each hit is re-read with `GET /repos/<r>/pulls/<n>` and
must pass `classify_pr`; a human PR whose title only mentions an agent, or
whose branch is `codex-chat-fix`, is dropped. The usual safeguards still apply
(excludes, shallow-cut check, backport check, `validate_entry`).

Rebase guard: API mode reads a PR's `merge_commit_sha` from git. A one-parent
commit counts as a squash merge only when its subject ends in `(#<pr>)` for
that same PR; otherwise it may be a rebase merge (its parent is the previous
rebased commit, not the target branch) or an edited title, and is dropped. A
two-parent commit must be `Merge pull request #<pr> from ...`. Narrow beats wrong.

Git mode needs about 3 minutes and a few hundred MB of cache. The clones are
shallow (`--since`, default 2025-01-01). An entry whose base sits on the
shallow cut is dropped, because its true merge-base could be older.

Limits of git mode: Codex and Devin PRs are often squash-merged under the
human's name with no trailer, so git history alone misses many of them. That is
why those two agents are the smallest groups here. `--source api --append
--agents codex,devin` (above) targets them by author, branch and PR-body link;
run it from an environment that can reach `api.github.com/repos/*` (the swarm
sandbox proxy only allows the session's own repo) and then update the counts in
"Current mix".
