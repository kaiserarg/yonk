# Yonk for Grok Build

`yonk.md` is a project rule that teaches Grok Build to check `yonk who`, claim
symbols with `yonk claim` before editing, and confirm the merge driver is
installed. Grok Build loads every `*.md` file in `.grok/rules/` (plain
Markdown, no front matter). `config.toml` registers the Yonk MCP server
(`yonk mcp`) as `[mcp_servers.yonk]`, so the agent can also call `claim` and
`who` as tools. `hooks/yonk.json` registers a `PreToolUse` hook for the
pre-edit radar (see "Pre-edit hook (provisional)" below).

## Install

1. Install Yonk (`npm i -g yonk-cli`, `cargo install yonk`, or the install
   script) and run `yonk setup` in the repository.
2. Copy the rule into the project:

   ```bash
   mkdir -p .grok/rules
   cp integrations/grok-build/yonk.md .grok/rules/yonk.md
   ```

   Grok Build also reads `AGENTS.md` and `CLAUDE.md`; if one of those already
   carries the Codex snippet (`integrations/codex/AGENTS.snippet.md`), you can
   skip this step. `grok inspect` lists the rule files it found.
3. Optional: register the MCP server for the project. Append our table to the
   project's `.grok/config.toml` (or create it):

   ```bash
   mkdir -p .grok
   cat integrations/grok-build/config.toml >> .grok/config.toml
   ```

   `grok mcp add --scope project` writes the same kind of entry. Grok Build
   also picks up a `yonk` server from the project's `.mcp.json` or
   `.cursor/mcp.json`, so a repository already set up for Claude Code or
   Cursor needs nothing more. `yonk mcp` finds the claim board from its working
   directory; if the tools report no repository, pass the path explicitly:
   `args = ["mcp", "--repo", "/path/to/repo"]`.

## Pre-edit hook (provisional)

Grok Build runs `PreToolUse` hooks from the project's `.grok/hooks/*.json`
files (https://docs.grok.com/build/features/hooks). `hooks/yonk.json`
registers Yonk's pre-edit radar hook, the same script Claude Code and Codex
use (`integrations/claude-code/hooks/yonk-radar.py`): before Grok Build edits
a file that another worktree, branch or live claim already changed, the hook
exits 2 and prints `{"decision": "deny", "reason": ...}`, which denies the
edit and hands the agent a one-line radar summary.

### Payload fields and sources

Checked on 2026-12-13 (bead yonk-fd4k, after yonk-t90s). The public
[hooks page](https://docs.grok.com/build/features/hooks) (the old
`docs.x.ai/build/features/hooks` URL redirects there) gives the config file,
the camelCase envelope and the deny answer, but no payload example, no edit
tool names and nothing about stderr. Everything else below was confirmed in
Grok Build's source at commit `2bdd1d6a` (2026-09-29), including the hook
guide it ships ([`10-hooks.md`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-pager/docs/user-guide/10-hooks.md)),
which is more complete than the public page. The table lives at the top of
`yonk-radar.py` (`GROK_EDIT_FIELDS`, `GROK_PATCH_TOOL`, `GROK_REASON_MAX`).

| Field | Value | Status | Source |
| --- | --- | --- | --- |
| Config | `.grok/hooks/*.json`, `{"hooks": {"PreToolUse": [{"matcher", "hooks": [{"type": "command", "command", "timeout"}]}]}}` | Confirmed | [hook docs](https://docs.grok.com/build/features/hooks) |
| Matcher | a plain name or `a\|b` list matches exactly (Claude names such as `Edit` also match the Grok tools they map to); anything else is an unanchored regex | Confirmed | [`matcher.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-hooks/src/matcher.rs), [`claude_alias.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-tools/src/types/claude_alias.rs) |
| Payload envelope | camelCase on stdin: `hookEventName` (`pre_tool_use`), `sessionId`, `cwd`, `workspaceRoot`, `timestamp`, `permissionMode`, `toolName`, `toolUseId`, `toolInput`, `toolInputTruncated` | Confirmed | [hook docs](https://docs.grok.com/build/features/hooks), [`10-hooks.md`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-pager/docs/user-guide/10-hooks.md), [`event.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-hooks/src/event.rs) |
| Snake_case copies | every payload also carries `tool_name`, `tool_input`, `session_id`, `tool_use_id`, `permission_mode`, and `hook_event_name` = `PreToolUse`, so the hook recognises Grok Build by `toolName`, not by a missing `tool_name` (before yonk-fd4k it did the latter and let every real Grok edit through) | Confirmed | `SNAKE_CASE_ALIASES` in [`event.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-hooks/src/event.rs) |
| Edit tool names | `search_replace` (also creates files), `hashline_edit`, `write`, `edit`, `apply_patch` | Confirmed | `WRITING_TOOL_WIRE_NAMES` in [`tool_taxonomy.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-tools/src/tool_taxonomy.rs) and each tool under [`implementations/`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-tools/src/implementations) |
| File field | `toolInput.file_path` for `search_replace`, `hashline_edit` and `write`; `toolInput.filePath` for `edit`; `apply_patch` names its files inside the Codex patch in `toolInput.patch` (not `command`). Paths are absolute or relative to `cwd` | Confirmed | the input structs in [`search_replace/mod.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-tools/src/implementations/grok_build/search_replace/mod.rs), [`hashline edit/types.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-tools/src/implementations/grok_build_hashline/edit/types.rs), [`opencode/write/mod.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-tools/src/implementations/opencode/write/mod.rs), [`opencode/edit/mod.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-tools/src/implementations/opencode/edit/mod.rs), [`codex/apply_patch/tool.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-tools/src/implementations/codex/apply_patch/tool.rs) |
| Truncated input | over 128 KiB, `toolInput` is the input's JSON text cut short plus ` [truncated]`, with `toolInputTruncated: true`; the hook reads a file path from it only when the whole value is there | Confirmed | `truncate_payload` in [`event.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-hooks/src/event.rs) |
| Deny | exit 2, plus `{"decision": "deny", "reason": ...}` on stdout; the reason reaches the model as the tool result `Hook denied: <reason>` | Confirmed | [hook docs](https://docs.grok.com/build/features/hooks), [`runner/command.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-hooks/src/runner/command.rs), `block_tool_call` in [`acp_session/hooks.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-shell/src/session/acp_session/hooks.rs) |
| Deny reason | clipped to 256 characters (`MAX_REASON_CHARS`); without a JSON reason, only the FIRST stderr line (also clipped) is used, and the rest of stderr goes to Grok's log, not to the model. So the hook keeps the full report on stderr and sends a one-line summary naming the change and `yonk radar <path>` | Confirmed | [`event.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-hooks/src/event.rs), [`runner/mod.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-hooks/src/runner/mod.rs) (`gate_outcome`), [`10-hooks.md`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-pager/docs/user-guide/10-hooks.md) (exit code table) |
| Timeout | `PreToolUse` defaults to 5 s, so `yonk.json` sets `"timeout": 30` (the radar call itself stops at 20 s); a timeout, crash or malformed output fails open unless `failClosed` is set, which `yonk.json` never does | Confirmed | [hook docs](https://docs.grok.com/build/features/hooks) |
| Which tools a session has | The session's agent type picks the tool set, and each model carries one (`agent_type` on its entry in the server's model catalog, or on a `[model.X]` entry in `config.toml`). The client default, used when neither sets one, is `grok-build-plan`, whose edit tool is `search_replace`. `codex` loads `apply_patch`; `opencode` loads `write` and `edit`. On top of that, `[toolset] file_toolset = "hashline"` in `config.toml`, or the server's `/v1/settings` `file_toolset`, swaps the file tools for `hashline_edit`. So `yonk.json` matches the edit tools of every set. Which agent type and file tool set the server serves for its default models, and whether an ACP client renames the tools (the source calls wire names "client-renameable"), needs one live session to see | Client side confirmed in source; server side UNCONFIRMED (bead yonk-whir) | `DEFAULT_AGENT_TYPE` and `agent_type` in [`agent/config.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-shell/src/agent/config.rs), the presets in [`xai-grok-agent/src/config.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-agent/src/config.rs), `resolve_file_toolset` in [`tools/config.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-shell/src/tools/config.rs), [`tool_taxonomy.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-tools/src/tool_taxonomy.rs) |

`hooks/yonk.json` matches `search_replace|hashline_edit|write|edit|apply_patch`,
the edit tools of every tool set Grok Build can load, so the hook fires
whichever set a model gets. A plain `|` list matches tool names exactly in
Grok Build (`matcher.rs`), so `edit` does not also match `hashline_edit`. If
the Claude Code hook in `.claude/settings.json` is installed too, its
`Edit|Write` matcher also fires on some of these. Anything else (another tool, a
truncated `toolInput` whose file path was cut, a payload without these
fields) is let through silently: the hook never blocks an edit it does not
understand. Without the hook, or for an edit it lets through, the agent can
run `yonk radar <path>::<symbol>` itself before editing; the rule in
`yonk.md` lists it.

### Install the hook

`yonk init --agent` installs it when the repository has a `.grok/` folder
(or with `--harness grok-build`): `.grok/hooks/yonk-radar.py` and
`.grok/hooks/yonk.json`. By hand:

```bash
mkdir -p .grok/hooks
cp integrations/claude-code/hooks/yonk-radar.py .grok/hooks/yonk-radar.py
cp integrations/grok-build/hooks/yonk.json .grok/hooks/yonk.json
```

Grok Build also runs the hooks in `.claude/settings.json` and
`.cursor/hooks.json` ([hook docs](https://docs.grok.com/build/features/hooks)).
If the Claude Code hook is installed too, both run for an edit; Grok Build
stops at the first deny, so the agent hears about a finding once, and a retry
goes through as usual (each copy remembers what it reported).

## Drift radar hook (provisional)

`hooks/dupes.json` runs `yonk dupes --from-hook` before an edit and warns when
the edit writes a function that is structurally the same as one already in
this worktree, another worktree or a local branch. It never blocks an edit.

`yonk init --agent` installs it as `.grok/hooks/yonk-dupes.json` next to the
radar hook (and `--undo` removes it). By hand:

```bash
mkdir -p .grok/hooks
cp integrations/grok-build/hooks/dupes.json .grok/hooks/yonk-dupes.json
```

What it relies on (same sources as the radar hook above):

| Field | Value | Status |
| --- | --- | --- |
| Payload envelope | `toolName`, `toolInput`, `cwd` (else `workspaceRoot`); the snake_case copies are ignored | Confirmed |
| Tools | `search_replace`, `write`, `edit`, `apply_patch` (plus the Claude Code names `Edit`, `MultiEdit`, `Write`, kept in case Grok sends them) | Confirmed in Grok Build's source |
| `toolInput` fields | `search_replace`: `file_path`, `old_string`, `new_string` (an empty `old_string` creates the file), `replace_all`; `write`: `file_path`, `content`; `edit`: `filePath`, `oldString`, `newString`, `replaceAll`; `apply_patch`: `patch` | Confirmed in Grok Build's source |
| `hashline_edit` | skipped: it addresses lines by hash, so the post-edit text cannot be worked out | n/a |
| Output | `{"systemMessage", "hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext"}}` on stdout, exit 0, as for Claude Code. Grok Build hands `additionalContext` (up to 10,000 characters) to the model after the call and ignores `systemMessage` on this event; a hook's stderr would only reach its log | Confirmed ([`10-hooks.md`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-pager/docs/user-guide/10-hooks.md), [`runner/mod.rs`](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-hooks/src/runner/mod.rs)) |
| Tool sets | as for the radar hook: the matcher covers the edit tools of every set except `hashline_edit`; which set the server picks for its default models is not yet seen live | Client side confirmed in source |

The table lives in `GROK_TOOLS` in `crates/yonk/src/dupes_hook.rs`. Any other
tool or input shape is let through silently.

Grok Build also runs the hooks in `.claude/settings.json`, so when the
Claude Code drift radar hook is installed too (`yonk init --agent` with both
harnesses), two copies of `yonk dupes --from-hook` see each Grok Build edit,
possibly at the same time. The first copy to start marks the call (its
`sessionId`, `toolUseId`, tool, input and `cwd`) under
`<git common dir>/yonk/dupes-hook-seen/` and answers; the other finds the
mark and stays silent, so the agent is warned once per edit. Marks expire
after 10 minutes and are pruned. A payload without `toolUseId`, or a mark
that cannot be written, gets an answer from every copy, as before.

## Heads-up notes

The provisional `PostToolUse` hook scans edits in the background.
`PreToolUse` supplies pending notes as additional context. Both events
await live confirmation. If Claude Code hooks also run, the shared queue
deduplicates scans and skips notes already delivered.
