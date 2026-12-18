# Yonk for Cursor

`rules/yonk.mdc` is a Cursor project rule (`alwaysApply: true`). It teaches
Cursor's agent to check `yonk who`, claim symbols with `yonk claim` before
editing, and confirm the merge driver is installed. `mcp.json` registers the
Yonk MCP server (`yonk mcp`), so the agent can also call `claim` and `who` as
tools instead of shelling out.

## Install

1. Install Yonk (`npm i -g yonk-cli`, `cargo install yonk`, or the install
   script) and run `yonk setup` in the repository.
2. Copy the rule into the project:

   ```bash
   mkdir -p .cursor/rules
   cp integrations/cursor/rules/yonk.mdc .cursor/rules/yonk.mdc
   ```

3. Commit `.cursor/rules/yonk.mdc` so every agent working in the repo gets it.
   Cursor lists it under Settings > Rules.
4. Optional: register the MCP server for the project.

   ```bash
   cp integrations/cursor/mcp.json .cursor/mcp.json
   ```

   If the project already has a `.cursor/mcp.json`, add the `yonk` entry to its
   `mcpServers` object instead. Prefer the project config: the server finds
   the claim board from its working directory, which is the project root only
   for project-level servers. Cursor lists the server under Settings > MCP;
   enable it there if asked.

   To register it globally in `~/.cursor/mcp.json` instead, use
   `yonk mcp --repo <path>` so the server finds the repository wherever
   Cursor starts it:

   ```json
   {
     "mcpServers": {
       "yonk": { "command": "yonk", "args": ["mcp", "--repo", "/path/to/repo"] }
     }
   }
   ```

   `--repo` takes the repository root or any directory inside it; Yonk exits
   at startup with an error if it is not inside a git repository. A global
   entry serves that one repository only: for several, add one entry each,
   under its own server name, or keep using project configs.

## Pre-edit hook (provisional)

`yonk init --agent` also installs the radar hook: the harness runs
`yonk radar` before every file write and blocks the write, once per finding,
when another worktree, branch or live claim already changed that file (see
[Pre-edit hook](../README.md#pre-edit-hook-yonk-radar-before-every-edit)). By
hand:

```bash
mkdir -p .cursor/hooks
cp integrations/claude-code/hooks/yonk-radar.py .cursor/hooks/yonk-radar.py
cp integrations/cursor/hooks/hooks.json .cursor/hooks.json   # or merge its preToolUse entry
```

Cursor documents `preToolUse` in `.cursor/hooks.json` (`version: 1`, flat
entries with `command` and a `matcher` regex on the tool name), project hooks
running from the project root, and exit code 2 to deny the call
(https://cursor.com/docs/agent/hooks). It does **not** yet document which
`tool_input` field names the file of an edit, so the fields the script reads
are provisional, the best-known shape until bead yonk-cs6 confirms them
against Cursor's docs:

| Cursor field | Value the hook reads | Status | Source |
| --- | --- | --- | --- |
| `hook_event_name` | `preToolUse` (or any payload with `cursor_version`) marks a Cursor payload | documented | https://cursor.com/docs/agent/hooks |
| `tool_name` | `Write`, `Delete` (the matcher `Write\|Delete`) | documented as matcher values | https://cursor.com/docs/agent/hooks |
| `tool_input.file_path` of `Write` | the file about to be written | provisional | Cursor staff reply, https://forum.cursor.com/t/pretooluse-hook-updated-input-silently-discarded-for-write-tool-file-creation-edit/165962 |
| `tool_input.file_path` of `Delete` | the file about to be deleted | provisional (assumed like `Write`) | none yet |
| `cwd`, else `workspace_roots[0]` | base for a relative `file_path` | documented | https://cursor.com/docs/agent/hooks |
| `conversation_id` | keys the once-per-finding memory | documented | https://cursor.com/docs/agent/hooks |

The table lives in the script as `CURSOR_EDIT_FIELDS`. Any Cursor payload it
does not cover (another tool, another field name, a non-object `tool_input`)
falls through silently: exit 0, nothing on stdout or stderr, so a wrong guess
never blocks the agent; it only means that edit goes unchecked. When the hook
blocks, it exits 2 and also prints Cursor's answer on stdout
(`{"permission": "deny", "user_message": ..., "agent_message": <radar report>}`).
The rule in `rules/yonk.mdc` still tells the agent to run `yonk radar` itself.

## Heads-up notes

The provisional `afterFileEdit` hook scans the edited file in the background.
The provisional `preToolUse` hook returns pending notes in `agent_message`
with permission set to `allow`. Both event formats await live confirmation.
