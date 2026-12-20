# Yonk for Gemini CLI

For optional session context, [install the `yonk orient --from-hook` hook](../README.md#gemini-cli) from [`hooks/orient.json`](hooks/orient.json).

`GEMINI.snippet.md` teaches Gemini CLI to check `yonk who`, claim symbols with
`yonk claim` before editing, and confirm the merge driver is installed. Gemini
CLI loads `GEMINI.md` context files from the project (and `~/.gemini/GEMINI.md`
for all your projects). `settings.json` registers the Yonk MCP server
(`yonk mcp`) under `mcpServers`, so the agent can also call `claim` and `who`
as tools. `hooks/settings.json` registers a `BeforeTool` hook for the
pre-edit radar (see "Pre-edit hook" below).

## Install

1. Install Yonk (`npm i -g yonk-cli`, `cargo install yonk`, or the install
   script) and run `yonk setup` in the repository.
2. Append the snippet to the project's `GEMINI.md`:

   ```bash
   cat integrations/gemini-cli/GEMINI.snippet.md >> GEMINI.md
   ```

   The snippet sits between `yonk: begin` and `yonk: end` HTML comments; to
   update it, replace that block with the new file. Run `/memory show` in
   Gemini CLI to check that it is loaded.
3. Optional: register the MCP server for the project. Add the `yonk` entry of
   our `mcpServers` object to the project's `.gemini/settings.json`, or copy
   ours if the project has none:

   ```bash
   mkdir -p .gemini
   cp integrations/gemini-cli/settings.json .gemini/settings.json
   ```

   Run `/mcp` in Gemini CLI to check the server and its tools.
   The Gemini CLI docs do not say which working directory a stdio server
   starts in; `yonk mcp` finds the claim board from its working directory, so
   if the tools report no repository, start Gemini CLI from the repository or
   pass the path explicitly: `"args": ["mcp", "--repo", "/path/to/repo"]`.

## Pre-edit hook (prepared, not active yet)

Gemini CLI runs `BeforeTool` hooks from `settings.json` before a tool call.
The matcher is a regular expression on the tool name; `write_file|replace`
are its file-editing tools. The payload carries `tool_name`, `tool_input` and
`cwd`, `$GEMINI_PROJECT_DIR` is the project root, the `timeout` is in
milliseconds, and exit code 2 blocks the call and hands stderr to the agent.

`hooks/settings.json` registers `.gemini/hooks/yonk-radar.py` (a copy of
`integrations/claude-code/hooks/yonk-radar.py`) for those tools. Today the
script only recognises Claude Code's tool names, so for Gemini CLI it lets
every call through: installing it is harmless but does nothing yet. A
follow-up bead (yonk-dff.2) teaches the script Gemini's payload; until then,
the snippet tells the agent to run `yonk radar <path>::<symbol>` itself before
editing. To install it ahead of time, copy the script to
`.gemini/hooks/yonk-radar.py` and merge the `hooks` object into
`.gemini/settings.json`.
