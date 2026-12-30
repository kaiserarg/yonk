# Yonk for Gemini CLI

In a repository, with Yonk installed (`npm i -g yonk-cli`,
`cargo install yonk`, or the install script):

```bash
yonk init --harness gemini-cli                 # GEMINI.md, MCP server, radar hook
yonk init --harness gemini-cli --orient-hook   # also the session-start hook
```

`yonk init --agent` does the same when it finds `.gemini/` or `GEMINI.md`. It
sets up the merge driver and the git hooks that check merges, and:

- adds the block of `GEMINI.snippet.md` to `GEMINI.md`, which Gemini CLI loads
  in every session;
- adds the Yonk MCP server (`yonk mcp`) to `mcpServers` in
  `.gemini/settings.json`, so the agent can call `claim` and `who` as tools;
- installs the [pre-edit radar hook](#pre-edit-hook);
- with `--orient-hook`, adds the session-start hook below to the same file.

Only Yonk's entries are added, and a second run changes nothing. A settings
file with comments or an unexpected shape is left alone and reported as
skipped. `--dry-run` prints what would change. To undo:

```bash
yonk init --agent --undo --harness gemini-cli
```

Run `/memory show` in Gemini CLI to check that `GEMINI.md` is loaded, and
`/mcp` to check the server and its tools. The Gemini CLI docs do not say which
working directory a stdio server starts in; `yonk mcp` finds the claim board
from its working directory, so if the tools report no repository, start Gemini
CLI from the repository or pass the path explicitly:
`"args": ["mcp", "--repo", "/path/to/repo"]`.

## Session-start hook

`--orient-hook` makes each session open with the `yonk orient` brief. It is
opt-in because it adds context to every session. It adds this to
`.gemini/settings.json`:

```json
{
  "hooks": {
    "SessionStart": [
      {
        "hooks": [
          {
            "name": "yonk-orient",
            "type": "command",
            "command": "yonk orient --from-hook gemini 2>/dev/null || true",
            "timeout": 10000
          }
        ]
      }
    ]
  }
}
```

- `--from-hook gemini` prints the brief as the JSON Gemini CLI expects from a
  hook. Without `yonk`, the hook prints nothing and the session starts as usual.
- There is no `matcher`: for session events Gemini CLI compares it as an exact
  string, not a regular expression, so `startup|resume|clear` would never match.
- `timeout` is in milliseconds.
- Gemini CLI ignores project settings, hooks included, in a folder you have not
  trusted, and warns before it runs a new or changed project hook.

## Install by hand

1. Run `yonk setup` in the repository.
2. Append the snippet to the project's `GEMINI.md` (or to
   `~/.gemini/GEMINI.md` for all your projects):

   ```bash
   cat integrations/gemini-cli/GEMINI.snippet.md >> GEMINI.md
   ```

   It sits between `yonk: begin` and `yonk: end` HTML comments; to update it,
   replace that block.
3. Optional: add the `yonk` entry of `settings.json` to `mcpServers` in the
   project's `.gemini/settings.json`, and the hook above to its `hooks`.
4. For the pre-edit hook, copy `integrations/claude-code/hooks/yonk-radar.py`
   to `.gemini/hooks/yonk-radar.py` and merge `hooks/settings.json` into the
   same `hooks`.

## Pre-edit hook

`yonk init` copies the radar script to `.gemini/hooks/yonk-radar.py` (from
`integrations/claude-code/hooks/yonk-radar.py`) and adds the `BeforeTool` hook
of `hooks/settings.json` to `.gemini/settings.json`, next to your own hooks.
Before a `write_file` or `replace`, the script runs `yonk radar` on the file
and, when another worktree, branch or claim already changed it, blocks the call
once and tells the agent what changed. Other payloads pass silently, and it
needs `python3` on `PATH`. To say what you are working on before you edit, use
`yonk claim`; `yonk who` lists the claims.

The matcher is a regular expression on the tool name. The payload carries
`tool_name`, `tool_input` and `cwd`, `$GEMINI_PROJECT_DIR` is the project root,
the `timeout` is in milliseconds, and exit code 2 blocks the call and hands
stderr to the agent. The drift radar and heads-up hooks do not read Gemini
CLI's edit tools yet, and the receipt says so.
