# Embedding Yonk in an agent harness

This guide is for tools that run many coding agents in parallel (Orca,
Conductor, OpenHands, Claude Squad and similar fleet managers). It covers the
four things a harness usually wants:

1. **Fewer false conflicts** when it merges agent branches: register Yonk as
   the git merge driver.
2. **Coordination** before agents start: the claim board (`yonk claim`,
   `yonk who`), from the CLI or over MCP.
3. **Machine-readable results**: every command a harness calls takes `--json`
   and prints one JSON document, versioned except for `yonk check`'s
   original report (see below).
4. **Lean, bounded text output**: agent output mode (no color, no pager, no
   hints) and a token budget with resume cursors on every command.

Yonk is a local binary. It needs no account, no server and no network access.

## 1. Install and register the merge driver

```bash
npm install -g yonk-cli            # or: cargo install yonk --version 0.0.1-beta.1
cd /path/to/repo && yonk setup     # git config + .gitattributes block
```

`yonk setup --global` registers it for every repository of the user instead.
After that, the merges the **git program** makes (`git merge`, `git rebase`,
`git cherry-pick`, also in a `git worktree`) use Yonk for the files `yonk setup`
lists in `.gitattributes`. A merge driver is a git feature that not every merge
runs. libgit2 (and so pygit2 and the other bindings built on it) reads
`.gitattributes` but never runs `merge.yonk.driver`, Jujutsu has its own merge
code (see [`docs/jj.md`](jj.md)), and the merge button on GitHub merges on
GitHub's servers, which don't get your git config. GitButler, which merges with
gitoxide, does run the driver, but not from an uncommitted `.gitattributes`, so
commit it. A tool whose merges skip the driver can call
`yonk merge BASE OURS THEIRS PATH -o OUT` itself ([section 3](#3-calling-the-merge-directly)),
or merge in-process with the
[Node](../crates/yonk-node/README.md) or [Rust](../crates/yonk-core/README.md)
package, or the [Python bindings](../crates/yonk-py/README.md). Which
orchestrators do what:
[the table](../integrations/orchestrators/README.md#which-merges-use-yonk).

### Check that a merge used Yonk

A repository can have `merge.yonk.driver` set and still merge without Yonk, with
no message. `yonk stats` counts the merges the driver ran, so look before and
after a merge in which both sides changed a file Yonk handles (git takes a file
only one side changed as it is, without calling any driver):

```bash
yonk stats          # merges:             0
git merge agent-7   # or your tool's merge
yonk stats          # merges:             1
```

If the count did not grow, Yonk was not used. `yonk stats --json` has the same
number in `merges`. Nothing is counted while `YONK_STATS=0` is set.

### Per-agent worktrees

Merge drivers live in the repository's shared git config, so one
`yonk setup` covers every `git worktree` the harness creates. Claims and
stats are stored in the common git dir (`<git-common-dir>/yonk/`), so all
worktrees of one clone see the same claim board.

## 2. Claims: tell agents what others are editing

Give each agent a stable id with `YONK_AGENT_ID` (else `YONK_AGENT`, else
the worktree path and a random id of the clone; `--agent <id>` on a command wins over both):

```bash
export YONK_AGENT_ID=agent-7
yonk claim --json src/api/users.ts::createUser   # claim one symbol
yonk claim --json src/db/schema.py --ttl 30m     # or a whole file
yonk who --json src/api/users.ts                 # who else is here?
yonk claim --json --release                      # done: drop all my claims
```

Prefer `YONK_AGENT_ID` for the id: `YONK_AGENT` also switches agent output
mode (section 4), so `YONK_AGENT=1` names an agent `1`, and a command run
with `--budget` or `--cursor` sees `YONK_AGENT` set to `0` or `1`.

`yonk claim` exits **4** when another agent holds an overlapping claim (the
document then has `"claimed": false` and lists the `conflicts`); `--force`
claims anyway. A harness can treat exit 4 as "pick another task".

Add `--sync` (or `--remote <name>`) to `yonk claim` and `yonk who` to share
the board across machines through the remote's `refs/yonk/claims`; with
`--json`, stdout stays a single document and sync notes go to stderr.

`yonk mcp` is a stdio MCP server exposing `claim`, `who` and other tools, for
harnesses that prefer MCP over shelling out (`docs/mcp.md` lists them).

```json
{ "mcpServers": { "yonk": { "command": "yonk", "args": ["mcp"] } } }
```

## 3. Calling the merge directly

A harness that merges files itself (outside `git merge`) can call the driver
with explicit paths and get a report back:

```bash
yonk merge --json --output merged.ts base.ts ours.ts theirs.ts src/app.ts
```

- `--output` writes the result there and leaves OURS untouched (without it,
  OURS is overwritten, as git expects).
- The last argument is the file's path in the repository; it picks the
  language.
- Exit code 0 means clean, 1 means conflict markers remain, 2 means an error
  (unreadable input, unwritable output).
- With `--json`, the report also lists **semantic findings** for a clean
  merge: possible silent breaks (a use of a symbol the other side renamed,
  the same name defined twice, a function both sides edited). Findings are
  warnings; they never change the exit code.
- Some breaks are only visible in the other files of a merge: new code that
  calls a method the other side deleted elsewhere, uses the old name of a C# type
  it renamed, imports an npm package it
  removed from `package.json`, or uses something that is in conflict in
  another file. As a git merge driver, Yonk leaves a conflict there. With
  `--output` it does the same when it can read the merge: run it inside the
  repository while git is merging or has stopped at a conflict (`git merge`,
  `git cherry-pick`, `git rebase`), with the OURS and THEIRS of that merge.
  **Otherwise these checks don't run**, and a clean result can call code that
  is gone. The report's `checks_not_run` names the ones that applied and
  didn't run; when it isn't empty, run `yonk check` on the merged tree or
  your tests before you trust a clean result.

Python example:

```python
import json, subprocess

def yonk_merge(base, ours, theirs, repo_path, out):
    p = subprocess.run(
        ["yonk", "merge", "--json", "--output", out, base, ours, theirs, repo_path],
        capture_output=True, text=True,
    )
    if p.returncode not in (0, 1):
        raise RuntimeError(p.stderr.strip())
    report = json.loads(p.stdout)
    assert report["schema"] == "yonk/merge" and report["schema_version"] == 1
    return report  # report["clean"], report["conflicts"], report["findings"]
```

TypeScript (Node) example:

```ts
import { spawnSync } from "node:child_process";

export function yonkWho(target?: string) {
  const args = ["who", "--json", ...(target ? [target] : [])];
  const p = spawnSync("yonk", args, { encoding: "utf8" });
  if (p.status !== 0) throw new Error(p.stderr.trim());
  const doc = JSON.parse(p.stdout);
  if (doc.schema !== "yonk/who" || doc.schema_version !== 1) {
    throw new Error(`unsupported yonk schema ${doc.schema}@${doc.schema_version}`);
  }
  return doc.claims as Array<{ agent: string; path: string; symbol: string | null }>;
}
```

## 4. Agent output mode, `--budget` and `--cursor`

Three global flags work on every command (put them before or after the
subcommand):

| Flag | Meaning |
|---|---|
| `--output-mode auto\|human\|agent` | How output is formatted; `auto` (the default) detects. |
| `--budget <TOKENS>` | Cap stdout at about this many tokens (1 token is about 4 bytes), cut at a line. |
| `--cursor <CURSOR>` | Resume output that `--budget` cut, with the same command and arguments. |

### Agent output mode

Yonk resolves one output mode per run, in this order:

1. The command's own `--json` wins: JSON mode (section 5).
2. `--output-mode human` or `--output-mode agent`.
3. `YONK_AGENT=1` (also `true`, `yes`) means agent; `YONK_AGENT=0` (also
   `false`, `no`) means human. Any other value, such as an agent id, is
   ignored here.
4. stdout is a terminal: human.
5. A harness marker is set and non-empty: agent. The markers are
   `CLAUDECODE`, `CURSOR_AGENT`, `GEMINI_CLI` and any `CODEX_*` or
   `AIDER_*` variable.
6. Otherwise human.

Agent and JSON mode are lean: yonk sets `NO_COLOR=1`, `PAGER=cat` and
`GIT_PAGER=cat` for itself and anything it spawns (git included), drops
`CLICOLOR_FORCE`, and prints help and usage errors without color. Commands
also drop their `hint:` lines as they adopt agent mode. Human output is
unchanged. Detection reads only the environment and whether stdout is a
terminal: no network, no process probing.

A harness that captures yonk's output through a pipe and sets none of the
markers gets human output; set `YONK_AGENT=1` (or pass
`--output-mode agent`) to be explicit.

### Budgets and cursors

`--budget` keeps whole lines of stdout while they fit in `TOKENS * 4`
bytes, never cutting a line in half, and always keeps at least one line so
paging moves forward. When lines remain, the output ends with:

```text
... truncated, 12 more; next: --cursor 40.1f3a9c07
```

Run the same command again with that cursor to get the next page; a page
that needs no truncation line is the last one. The budget may change
between pages; the command and its other arguments may not.

```bash
yonk outline src/big.ts --budget 500
# ...
# ... truncated, 80 more; next: --cursor 61.9b2e04d1
yonk outline src/big.ts --budget 500 --cursor 61.9b2e04d1
```

What a harness should know:

- **Every command** takes them: yonk runs itself once more as a child with
  stdout captured and pages that child's lines. The command itself does
  not know it is being paged.
- **The command runs again for each page.** A cursor is a line offset plus a
  hash of the arguments, not saved state, so it is only exact while the
  output is stable (same repository state). Don't page commands with side
  effects (`yonk claim`, `yonk merge`): each page repeats the action.
- **Exit code and stderr pass through** from the child unchanged; only
  stdout is paged.
- **`--json` is never cut**: its document is one line, and a page always
  keeps one line whole, however small the budget.
- **Errors exit 2** with a message on stderr and nothing on stdout: a
  malformed cursor, a cursor from a different command or arguments, or
  `--budget 0`. A harness never gets a silently wrong page.
- `--cursor` without `--budget` prints everything from the cursor on.

## 5. JSON output reference (schema version 1)

Rules that hold for every document:

- `--json` prints **one** JSON document on stdout and nothing else there
  (one line for most commands; `radar`, `verify`, `preview`, `bench`,
  `bench compare`, `policy check`, `queue status` and `check --base` print
  it pretty). When the command fails, that document is a
  [`yonk/error`](#yonkerror) document (the text still goes to stderr, and
  the exit code is unchanged).
- Every document of every `--json` command is an object with `schema`
  (`"yonk/<command>"`, subcommands joined with `-`: `yonk/policy-check`,
  `yonk/queue-status`, `yonk/bench-compare`) and `schema_version` (an
  integer, currently `1`). Check both.
- Within one `schema_version`, fields are only **added**, never renamed,
  removed or retyped. Ignore fields you don't know. A breaking change bumps
  `schema_version` for every schema at once.
- Optional values are present as `null`, never missing, so each document of
  one schema always has the same keys.
- Timestamps are Unix seconds.

Every `--json` output has a published JSON Schema (draft 2020-12) in
[`schemas/`](../schemas/), one file per command:
`schemas/<command>.schema.json` (for example
[`schemas/merge.schema.json`](../schemas/merge.schema.json)). Validate
against these instead of copying the examples below.
`crates/yonk/tests/json_schemas.rs` checks every command's real output
against its schema, and the exact shapes are pinned by snapshot tests in
`crates/yonk/src/json_out.rs`.

### `yonk/merge` (`yonk merge --json`)

```json
{
  "schema": "yonk/merge",
  "schema_version": 1,
  "path": "src/a.ts",
  "output": "/tmp/out.ts",
  "language": "typescript",
  "strategy": "entity",
  "fallback_reason": null,
  "clean": true,
  "conflicts": 0,
  "git_text_taken": false,
  "findings": [
    {
      "path": "src/a.ts",
      "kind": "broken-reference",
      "symbol": "foo",
      "side": "ours",
      "message": "..."
    }
  ],
  "checks_not_run": []
}
```

| Field | Meaning |
|---|---|
| `path` | The repository path used for language detection. |
| `output` | Where the merged text was written. |
| `language` | `typescript`, `tsx`, `javascript`, `python`, `go`, `java`, `rust` or `other`. |
| `strategy` | `trivial` (one side unchanged), `entity` (merged function by function), `git-identical` (git's own clean result: no structural change, or see `git_text_taken`) or `line` (whole-file line merge). |
| `fallback_reason` | For `line`: `unsupported-language`, `too-large`, `parse-error`, `parse-cancelled` (a parse over its time or work budget), `invalid-result`, `ambiguous`, `entity-conflict`, `lines-not-kept` (the entity merge lost, doubled or brought back a line, so git's conflict is used) or `cross-file-conflict` (the code a side added uses something that another file of the merge has in conflict or deletes, so git's own conflict is kept); otherwise `null`. |
| `clean` | `true` when no conflict markers remain. |
| `conflicts` | Number of conflict blocks left. |
| `git_text_taken` | `true` when git and Yonk both merged cleanly with different texts, so git's text is the result. |
| `findings` | Semantic-check findings (see `yonk check --json`); always `[]` when the merge left conflicts. |
| `checks_not_run` | For a clean merge, the checks that apply to it but could not read the other files of a git merge ([section 3](#3-calling-the-merge-directly)): `deleted-method`, `renamed-type` (C# only: a use of the old name of a type the other side renamed), `npm-dependency` (a new import of a package the other side removed) and `cross-file-conflict` (a use of something another file has in conflict; it needs the record the merge driver keeps during a `git merge`). `[]` when they ran or had nothing to check. |
| `dry_run` | `true` with `--dry-run`: the merge ran in memory and nothing was written to `output`. |

### `yonk/claim` (`yonk claim --json`)

```json
{
  "schema": "yonk/claim",
  "schema_version": 1,
  "action": "claim",
  "agent": "bob",
  "branch": "feat/y",
  "targets": ["src/a.ts::foo"],
  "claimed": false,
  "released": 0,
  "conflicts": [
    {
      "agent": "alice",
      "branch": "feat/x",
      "path": "src/a.ts",
      "symbol": "foo",
      "intent": "replace",
      "created_at": 1000,
      "ttl_secs": 7200,
      "expires_at": 8200
    }
  ]
}
```

`action` is `claim` or `release`. For a claim, `claimed` says whether it was
recorded and `conflicts` lists the overlapping live claims of other agents
that clash with the requested `--intent`
(they are listed even when `--force` recorded the claim). For `--release`,
`released` is the number of claims dropped, `branch` is `null`, and an empty
`targets` means "all of this agent's claims". `dry_run` is `true` with
`--dry-run`: `claimed` and `released` then say what *would* happen, read from
the local board, and nothing was written.

### `yonk/who` (`yonk who --json`)

```json
{
  "schema": "yonk/who",
  "schema_version": 1,
  "claims": [
    {
      "agent": "alice",
      "branch": "feat/x",
      "path": "src/a.ts",
      "symbol": null,
      "intent": "replace",
      "created_at": 1000,
      "ttl_secs": 7200,
      "expires_at": 8200
    }
  ]
}
```

Only live (unexpired) claims are listed. `symbol` is `null` for a
whole-file claim. `intent` is what the claiming agent plans to do
(`replace`, `extend`, `remove` or `read`; claims written before intents existed
read as `replace`). With `--intent`, only other agents' claims that clash with
that plan are listed, and the exit code is 4 when there are any.

### `yonk/stats` (`yonk stats --json`)

```json
{
  "schema": "yonk/stats",
  "schema_version": 1,
  "merges": 2,
  "clean": 1,
  "conflicted": 1,
  "merges_saved": 1,
  "conflicts_avoided": 2,
  "conflicts_left": 1,
  "skipped_lines": 0,
  "breaks_caught": 0,
  "clean_merges_refused": 0,
  "git_text_taken": 0,
  "views": 3,
  "view_bytes": 900,
  "view_git_bytes": 12900,
  "tokens_saved": 3000,
  "by_language": { "go": { "merges": 1, "conflicts_avoided": 2 } },
  "by_strategy": { "entity": { "merges": 1, "conflicts_avoided": 2 } }
}
```

`merges_saved` counts merges a line merge would have conflicted on but Yonk
merged cleanly; `conflicts_avoided` counts conflict blocks removed.
`breaks_caught` counts breaks in git's clean line merge that Yonk refused:
semantic check findings (a dangling reference, a clashing definition) and
literal keys both sides added differently (git's result holds the key
twice). `clean_merges_refused` counts merges git would have merged cleanly
where Yonk kept a conflict on structure alone, with no semantic finding (an
edit to a definition the other side deleted or moved, a keyed statement
added twice, overlapping edits git lined up differently); they are not
breaks caught. `git_text_taken` counts merges where git and Yonk both merged
cleanly with different texts, so git's text was the result. The
`by_strategy` keys are the stats file's names (`entity`, `line:parse-error`,
...). `views` counts agent-mode views (`yonk diff` and `yonk diff --entity`
in agent or JSON output), `view_bytes` what they printed and
`view_git_bytes` an estimate of what `git diff` would have printed for the
same files; `tokens_saved` is the difference at 1 token ~ 4 bytes (the
ratio `--budget` uses), never negative. Set `YONK_STATS=0` to stop the
merge driver and the views from recording.

### `yonk check --json`

`yonk check` keeps every key of its original report, which agents already
parse, with the `schema` (`yonk/check`) / `schema_version` envelope added in
front; its verdict is `clear` (not `clean`). After a merge
(`yonk check [REV] --json`) it prints one line:

```json
{
  "schema": "yonk/check",
  "schema_version": 1,
  "merge": "3f2c9a1e...",
  "ours": "8d01b2c4...",
  "theirs": "a77e0f93...",
  "base": "51c3d8e2...",
  "files": 1,
  "clear": true,
  "findings": [
    {
      "path": "src/a.ts",
      "kind": "both-edited",
      "symbol": "Cls.run",
      "side": null,
      "message": "..."
    }
  ]
}
```

`merge` is `null` for a merge in progress. In PR mode
(`yonk check --base B --head H --json`) it prints `findings` (each with a
best-effort `line`), `conflicts` (paths the merge leaves conflicted),
`files` and `clear`. Both shapes are pinned by `schemas/check.schema.json`;
fields are only ever added. `clear` is `false` when a finding counts as a
break (any kind but `both-edited`, or any finding with `--strict`).

Each finding's `kind` is `broken-reference` (a use of a symbol that `side`
renamed or deleted), `duplicate-definition` (the same name defined
differently by both sides), `both-edited` (both sides edited the same
definition, or `side` renamed a member all over the file and the other side
added a use of the old name; review it), `arity-mismatch`, `missing-field` or
`lockfile-mismatch` (a merged npm lockfile that no longer matches the
merged `package.json`, so `npm ci` rejects it; only from `yonk check`) or
`pin-mismatch` (a Python `name==version` pin that the merge left at different
versions across `requirements*.txt`, `pyproject.toml`, constraints files and
`manifest.json`; the symbol is the package; only from `yonk check`). `side` is
`ours`, `theirs` or `null`. The same finding objects appear in
`yonk/merge`'s `findings`.

### Every other `--json` command

The other commands put the same envelope (`schema`, `schema_version`) first
in their documents; the rest of each document is described in its schema
file under `schemas/`:

| Command | `schema` |
| --- | --- |
| `yonk radar --json` | `yonk/radar` |
| `yonk blame --json` | `yonk/blame` |
| `yonk outline --json` | `yonk/outline` |
| `yonk show --json` | `yonk/show` |
| `yonk find --json` | `yonk/find` |
| `yonk preview --json` | `yonk/preview` |
| `yonk verify --json` | `yonk/verify` |
| `yonk status --json` | `yonk/status` |
| `yonk bench --json` | `yonk/bench` |
| `yonk bench compare --json` | `yonk/bench-compare` |
| `yonk policy check --json` | `yonk/policy-check` |
| `yonk queue status --json` | `yonk/queue-status` |
| `yonk queue wait --json` | `yonk/queue-wait` |
| `yonk dupes --json` | `yonk/dupes` |
| `yonk context --json` | `yonk/context` |
| `yonk edit <op> --json` | `yonk/edit-<op>` (`edit-replace`, `edit-insert-after`, `edit-insert-before`, `edit-rename`, `edit-delete`) |
| `yonk explain --json` | `yonk/explain` |
| `yonk bench edit --json` | `yonk/bench-edit` |
| `yonk audit --json` | `yonk/audit` (the records are under `records`) |
| `yonk audit verify --json` | `yonk/audit-verify` |

Six of them (`radar`, `blame`, `status`, `bench`, `bench compare`,
`queue status`) also carry an older `version` field. It always equals
`schema_version` and is kept only for readers written before the envelope;
read `schema_version` instead. The envelope was added in place (still
`schema_version` 1): readers that ignore unknown keys, as the rules above
ask, need no change. (`dupes`, `explain` and `bench edit` have a `version`
of their own report format; it is not tied to `schema_version`.) The one
exception is `yonk audit --json`, which used
to print a bare array: it now prints an object with the records under
`records`.

### `yonk/error`

Any command run with `--json` that fails prints this instead of its own
document:

```json
{
  "schema": "yonk/error",
  "schema_version": 1,
  "code": "board-locked",
  "message": "timed out waiting for the claim board lock ...",
  "next_step": "another yonk process holds the claim board lock: wait a few seconds and run the same command again",
  "retryable": true,
  "exit_code": 2
}
```

`code` is stable; branch on it, not on `message`. The codes are `usage`,
`invalid-argument`, `not-a-repo`, `not-found`, `permission-denied`,
`board-locked`, `board-corrupt`, `dry-run-unsupported`, `io` and `failed`.
`retryable` is `true` when running the same command again unchanged may
succeed. `exit_code` is the process's exit code: 2, except for `radar`,
`check` and `show`, which reserve 2 for a result and report errors with 1.
For `show`, a name that is not in the file is `not-found`, with the closest
names in `message`.

### `yonk/capabilities` (`yonk capabilities --json`)

One call tells an agent everything it would otherwise discover by trial:
every command (leaf subcommands such as `queue run` included) with its
`usage`, `flags`, `exit_codes`, whether it takes `--json`, whether it
`changes_files` (and what it `writes`), and what `--dry-run` does there;
plus the `error_codes` above with their `next_step` and `retryable`. The
full document is pinned by `crates/yonk/tests/fixtures/capabilities.json`.

`--dry-run` is a global flag every command accepts. Its `dry_run` mode per
command is `preview` (the command writes; with `--dry-run` it reports what it
would change and writes nothing: `setup`, `init`, `merge`, `claim`, `edit`,
`refactor`, `check --fix`, and `verify`, which lists instead of running tests), `no-op` (a read-only
command; it runs as usual) or `refused` (the action is the point: `mcp`,
`daemon`, `queue enqueue|dequeue|run`; it exits with `dry-run-unsupported`
and names the read-only alternative, such as `yonk queue status`).

### `yonk/log` (`yonk log --json`)

```json
{
  "schema": "yonk/log",
  "schema_version": 1,
  "range": "HEAD",
  "paths": [],
  "entity": null,
  "commits": [
    {
      "sha": "4cdf15e2090d0b5972cf2e95994bfd4f61fcf09d",
      "short": "4cdf15e",
      "parents": ["5afb0bc84619e1814485876135f1c6b08ed178bd"],
      "merge": false,
      "author": "Ann",
      "author_kind": "agent",
      "subject": "feat: wave",
      "bead": "yonk-1",
      "files": [
        {
          "path": "src/app.py",
          "from": null,
          "status": "modified",
          "entities": [
            { "name": "greet", "kind": "function", "change": "modified", "from": null },
            { "name": "wave", "kind": "function", "change": "added", "from": null }
          ]
        }
      ],
      "entity": null
    }
  ]
}
```

That is `yonk log --entities --json`. Commits come newest first, at most
`-n` of them (default 20). The machine-readable schema is
[`schemas/log.schema.json`](../schemas/log.schema.json).

| Field | Meaning |
|---|---|
| `range` | The revision or range walked (`HEAD` when none was given). |
| `paths` | The arguments after `--`, as given. |
| `entity` | `path::entity` when following one entity (`-- path::entity`); otherwise `null`. |
| `commits` | One object per commit, newest first. |
| `commits[].sha`, `short` | Full and 7-character hash. |
| `commits[].parents` | Parent hashes; `[]` for a root commit. |
| `commits[].merge` | `true` when the commit has more than one parent. |
| `commits[].author` | The author name. |
| `commits[].author_kind` | `agent` (a bot-suffixed author name or email, or an agent trailer such as `Agent:`, `Claude-Session:` or a `Co-Authored-By:` naming a coding agent) or `person`. |
| `commits[].subject` | The first line of the message. |
| `commits[].bead` | The id from a `Bead:` trailer, else `null`. |
| `commits[].files` | With `--entities`: what the commit changed against its first parent, one object per file; otherwise `null`. |
| `commits[].entity` | With `-- path::entity`: how this commit changed that entity; otherwise `null`. |

Each `files` entry has `path`, `from` (the old path of a renamed file, else
`null`), `status` (`added`, `deleted`, `modified` or `renamed`) and
`entities`: one change object per entity the commit touched in that file.

A change object has `name`, `kind` (`function`, `class`, `method`, ...),
`change` (`modified`, `added`, `deleted` or `renamed`) and `from` (the old
name for `renamed`, else `null`). In entity history (`commits[].entity`)
it also has `path`, the file's path at that commit; `kind` is `null`; and
`change` can also be `changed` (the parent version could not be parsed) or
`merge` (the entity changed in a merge commit):

```json
{ "name": "greet", "kind": null, "change": "modified", "from": null, "path": "src/app.py" }
```
