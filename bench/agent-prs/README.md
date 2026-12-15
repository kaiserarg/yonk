# Agent-PR benchmark corpus

Merges of pull requests written by coding agents (OpenAI Codex, GitHub Copilot
coding agent, Claude Code, Devin, Cursor), for the head-to-head benchmark
(yonk-slg.7). Agent merges differ from human ones (AgenticFlict reports that
27.7% of agent PRs conflict), so they get their own corpus next to the
human-merge one.

| File | What it is |
| --- | --- |
| `corpus.toml` | The corpus: 305 merges from 17 public repos, pinned by sha. References only, no file contents. |
| `repos.toml` | The repos scanned, each with its main language and a per-repo cap. |
| `collect.py` | Regenerates `corpus.toml`. Never run by the benchmark. |
| `exclude.toml` | PRs `collect.py` always leaves out, each with a reason. |
| `fixtures/api_pulls.json` | Pull-request objects in the shape `GET /repos/{o}/{r}/pulls` returns, used by the offline tests. |
| `test_collect.py` | `python3 -m unittest` (run it from this folder). No network access needed. |

Current mix: TS 108, JS 18, Python 107, Go 72; Claude Code 128, Cursor 71,
Copilot 69, Codex 29, Devin 8; 75 real merge commits and 230 squash merges.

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

# By hand, with the REST API (lists PRs by author, branch and body):
GITHUB_TOKEN=... python3 bench/agent-prs/collect.py --source api --pages 5
```

Git mode needs about 3 minutes and a few hundred MB of cache. The clones are
shallow (`--since`, default 2025-01-01). An entry whose base sits on the
shallow cut is dropped, because its true merge-base could be older.

Limits of git mode: Codex and Devin PRs are often squash-merged under the
human's name with no trailer, so the API mode (rule 1, branch names of squash
merges) finds more of them. That is why those two agents are the smallest
groups here.
