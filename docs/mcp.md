# Yonk MCP server

`yonk mcp` runs a [Model Context Protocol](https://modelcontextprotocol.io)
server over stdio, so coding agents (Claude Code, Codex, Cursor and any other
MCP client) can call Yonk's claim board, its token-lean views (outline,
show, blame) and drift radar (`similar`) as tools.

## Tools

Tool definitions are loaded into every agent session, so `tools/list` is
kept under 3,000 bytes (a test in `crates/yonk/src/mcp.rs` enforces it): each
description is one short sentence, and each input schema lists only the
arguments most calls need, as bare types. Every argument in the table below
works whether or not the schema lists it; the ones left out of the schema are
marked *(unlisted)*. A bad or missing argument comes back as a tool error that
says what was expected.

| Tool | Arguments | What it does |
| --- | --- | --- |
| `claim` | `targets` (array of `<path>` or `<path>::<symbol>`), `ttl` (e.g. `30m`, default `2h`), `intent` *(unlisted)* (`replace` default, `extend`, `remove` or `read`), `release` (bool), `force` *(unlisted)* (bool), `agent` *(unlisted)* (string), `sync` (bool), `remote` *(unlisted)* (string) | Claims files or functions before editing them. If another agent holds an overlapping claim with a clashing intent, nothing is claimed and the result lists the holders and their intents; pick other work, or pass `force: true` only if you must edit anyway. Claims expire after `ttl`; claiming again refreshes them. Extend+extend and anything+read are compatible; replace or remove clash with any other writer. `release: true` drops claims (all of yours when `targets` is empty). |
| `who` | `target` (optional), `intent` *(unlisted, needs `target`)*, `agent` *(unlisted)*, `sync` (bool), `remote` *(unlisted)* (string) | Lists live claims with their intents, optionally only those overlapping `target`. With `intent`, lists only other agents' claims that would clash with that plan. |
| `yonk_version` *(unlisted)* | none | Returns the yonk version. Left out of `tools/list` (the version is already in `initialize`'s `serverInfo.version`) but still callable, so existing clients keep working. |
| `yonk_outline` | `paths` (array of file paths, required), `rev` *(unlisted)* (string), `json` *(unlisted)* (bool) | Lists each file's entities (kind, name, line range; members indented), like `yonk outline`. |
| `yonk_show` | `target` (`<path>::<name>` or `<path>::<Class>.<member>`, required), `rev` *(unlisted)* (string), `json` *(unlisted)* (bool), `with_callers` *(unlisted)* (bool: also list the entities in the file that call it) | Returns one entity's source and line range, like `yonk show`. A missing or ambiguous name is a tool error listing the closest names or the candidates. |
| `yonk_blame` | `target` (`<path>::<name>`, required), `limit` *(unlisted)* (integer >= 1, default 5), `json` *(unlisted)* (bool) | Lists the commits that changed one entity, newest first, following renames, like `yonk blame`. |
| `refactor` | `op` (`rename` or `signature`, required), `file` (required), `symbol` (required), `to` (rename), `changes` (signature: array of `{change: "add", index, param, arg}`, `{change: "remove", index}`, `{change: "move", from, to}`, applied in order), `dry_run` *(unlisted)* (bool), `commit` *(unlisted)* (bool), `message` *(unlisted)* (string, with `commit`) | Renames a top-level function or changes its parameters and rewrites every caller, all or nothing, like `yonk refactor --json`. Returns the `yonk/refactor` document (`schemas/refactor.schema.json`); a refused refactor is a tool error carrying the same document. |
| `yonk_edit` | `target` (`<path>::<name>` or `<path>::<Class>.<member>`, required), `op` (`replace`, `insert_after`, `insert_before`, `delete`, `rename` or `patch`, required), `text` (new code, for replace and the inserts), `old` and `new` (for patch), `new_name` (for rename), `file_wide` *(unlisted)* (bool: rename every use in the file), `dry_run` *(unlisted)* (bool), `force` *(unlisted)* (bool), `json` *(unlisted)* (bool) | Edits one entity by name, like `yonk edit`: no old text to match (`patch` is a search-and-replace where `old` only has to be unique inside the entity, and indentation differences still match), new text re-indented to where it lands, the file re-parsed before it is written (an edit that breaks it is a tool error and nothing is written), and the entity claimed for you (another agent's clashing claim is a tool error unless `force`). |
| `radar` | `target` (`<path>` or `<path>::<symbol>`, required), `agent` *(unlisted)* (string) | Before an edit, checks whether another local worktree, branch or live claim already changed or claimed the target, like `yonk radar --json`: `clear`, and `hits` with each branch's change and their version. |
| `conflicts` | `paths` *(unlisted)* (array of files or directories), `max_bytes` *(unlisted)* (integer: trim each packet to about this many bytes) | Lists the conflict packets a merge left, one entity at a time, like `yonk conflicts --json`. |
| `resolve` | `target` (`<path>::<entity>` or `<path>::c1`, required), `text` (the entity's new source) or `take` (`ours`, `theirs`, `union`), `dry_run` *(unlisted)* (bool) | Applies a fix to one conflicted entity and re-checks the file (it must parse, every name must resolve, nothing one side deleted may come back), then stages the file once no conflict is left, like `yonk resolve`. A refused fix is a tool error carrying the JSON document with its `reasons`. |
| `similar` | `code` (string) with `path` (string), or `target` (`<path>::<name>`); `threshold` *(unlisted)* (number 0 to 1, default 0.8) | Drift radar: lists the functions in this worktree, the other local worktrees and the local branches that are structurally similar to `code` (or to the existing function `target`), one line per match with similarity, name, location and branch or worktree; or `no similar function found`. Agents call it before writing a new helper. |
| `headsup` | `peek` (boolean), `impact` (`<path>::<entity>`); `agent` *(unlisted)* (string) | Heads-up notes: this agent's pending notes, one per function its code uses that another agent changed, as the `yonk/headsup` document `yonk headsup --json` prints, marked delivered so each note comes back once (`peek: true` leaves them pending). With `impact`, before changing a contract: the other worktrees and branches whose own code uses that entity. For harnesses without hooks. |
| `queue` *(unlisted)* | `pr` (integer), `remote` (string) | Reads the [merge queue](guides/merge-queue.md). Without `pr`: whether main is broken (which holds pull requests back), the next batch, and the waiting pull requests in order. With `pr`: its place, or its last result: landed with the commit, or sent back with the reason, the kind (`conflict`, `semantic-check`, `quick`, `tests` or `timeout`), the pull request it clashed with if known, the failed tests and the command that shows the log. A paused queue, an outage of CI and (with `pr`) what the pull request waits for come first, one line each, in the words of `yonk queue status`, with what to do: nothing, since the place is kept. It reads the local `refs/yonk/queue`, or the one on `remote`, like `yonk queue status`, and changes nothing: queue and dequeue on the command line. Plain text of at most 2,000 bytes, cut at a line, which then names the command that prints the rest. Left out of `tools/list`, which has no room for it, so tell your agent to call it, for example in `AGENTS.md`. |

Results are JSON text, except where the table says otherwise. Bad arguments come back as tool errors (`isError: true`),
never as a crash.

## Resource and push notices

The claim board is the resource `yonk://claims` (`resources/list`,
`resources/read`): every live claim, plus `changed`, the commits other
branches and worktrees made to the entities your agent claimed. Call
`resources/subscribe` on it and the server sends
`notifications/resources/updated` (with the new changes under
`params._meta["yonk/changed"]`) whenever another branch commits a change to
one of your claimed entities, so agents don't have to poll `radar`. Changes
already there when you subscribe or claim are the baseline and are not
pushed; a commit after the claim is pushed even if it lands before the next
rescan. Uncommitted edits are not pushed. The server rescans every
`YONK_MCP_POLL_MS` milliseconds (default 2000). Your agent is
`$YONK_AGENT_ID`, else `$YONK_AGENT`, else the worktree path and a random id of the clone; claims made through `claim` with an explicit `agent` are watched too.

The view tools (`yonk_outline`, `yonk_show`, `yonk_blame`) run the same code
as the CLI commands and return the same text (or, with `json: true`, the same
JSON). Paths are relative to the server's working directory: the repository
root, or the directory given with `--repo`. Their input schemas list only the
main argument (`rev`, `json`, `with_callers` and `limit` work too):

```json
{"name": "yonk_outline", "inputSchema": {"type": "object", "required": ["paths"],
  "properties": {"paths": {"type": "array", "items": {"type": "string"}}}}}
{"name": "yonk_show", "inputSchema": {"type": "object", "required": ["target"],
  "properties": {"target": {"type": "string"}}}}
{"name": "yonk_blame", "inputSchema": {"type": "object", "required": ["target"],
  "properties": {"target": {"type": "string"}}}}
```

The `refactor` tool is the way for an agent to rename a function or change
its signature: use it instead of hand-editing callers. Its result includes a
`Yonk-Refactor: {...}` trailer line (the operation as one line of JSON);
`commit: true` commits the rewritten files with it, otherwise put the line in
your commit message. When another branch is merged, Yonk reads the trailer
and replays the refactor onto the callers that branch added, so a parallel
agent's new call to the old name or signature doesn't break the build.

`similar` is drift radar on demand, the same index and matching as `yonk dupes`
and its pre-edit hook: similarity ignores names, comments, literals and layout,
and functions shorter than about 40 tokens are not compared. `path` picks the
language and, with `code`, a function of the same name in that file is not
reported as a duplicate of itself. Its input schema and an example result:

```json
{"name": "similar", "inputSchema": {"type": "object",
  "properties": {"code": {"type": "string"}, "path": {"type": "string"},
                 "target": {"type": "string"}}}}
```

```text
fmtDay (src/a.ts) is similar to:
  100% formatDate at src/util/date.ts:3-9 (this worktree)
   92% formatDate at src/util/date.ts:3-9 on branch agent/x (worktree /work/x)
Reuse or import an existing function instead of writing a copy, unless the duplication is intended.
```

The server uses the claim board of the git repository it is started in
(`.git/yonk/claims.json`, shared by all worktrees), the same board as
`yonk claim` and `yonk who`. The agent id is `agent` if passed, else
`$YONK_AGENT_ID`, else `$YONK_AGENT`, else the worktree path and a random id of the clone, so give each
parallel agent its own worktree or set `YONK_AGENT_ID` (or `YONK_AGENT`).

Agents on different machines share claims with `sync: true` (or `remote:
"<name>"`, which implies it; default remote `origin`), the same as
`yonk claim --sync` and `yonk who --sync`: claims travel through the remote's
`refs/yonk/claims` ref. `claim` then checks other machines' claims before
writing and publishes after; `who` returns an object `{claims, remote,
synced}` instead of a bare array. A sync failure (offline, unknown remote)
never fails the call: local claims are used and the result has `synced:
false` and a `warning`.

## Claude Code

From the repository root:

```bash
claude mcp add yonk -- yonk mcp
```

To share it with everyone on the project, add `--scope project`, which writes
`.mcp.json`:

```json
{
  "mcpServers": {
    "yonk": { "command": "yonk", "args": ["mcp"] }
  }
}
```

## Codex

In `~/.codex/config.toml`:

```toml
[mcp_servers.yonk]
command = "yonk"
args = ["mcp"]
```

Or: `codex mcp add yonk -- yonk mcp`.

## Cursor

In `.cursor/mcp.json` (project) or `~/.cursor/mcp.json` (global):

```json
{
  "mcpServers": {
    "yonk": { "command": "yonk", "args": ["mcp"] }
  }
}
```

The server finds the repository from its working directory. If a client
starts it elsewhere (a global config may), every call returns "not inside a
git repository": use the project-level config, or pass the repository
explicitly with `--repo`:

```json
{ "command": "yonk", "args": ["mcp", "--repo", "/path/to/repo"] }
```

`--repo` accepts the repository root or any directory inside it (a linked
worktree works too, and shares the main checkout's claim board). A missing
directory or one outside any git repository makes `yonk mcp` exit at startup
with an error, rather than serve a session whose every call fails.

Ready-made file: `integrations/cursor/mcp.json`.

## OpenCode

In the project's `opencode.json` (ready-made: `integrations/opencode/opencode.json`):

```json
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "yonk": { "type": "local", "command": ["yonk", "mcp"], "enabled": true }
  }
}
```

## Try it by hand

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"sh","version":"0"}}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"claim","arguments":{"targets":["src/api.ts::login"]}}}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"who","arguments":{}}}' \
  | yonk mcp
```

## Why not `rmcp`

The server is a small hand-written JSON-RPC 2.0 loop on `serde_json`
(`crates/yonk/src/mcp.rs`). The official Rust SDK, `rmcp`, needs the tokio
async runtime, which nothing else in the CLI uses; the protocol surface Yonk
needs (`initialize`, `ping`, `tools/list`, `tools/call`) is small enough that
the extra dependency weight and startup cost aren't worth it.
