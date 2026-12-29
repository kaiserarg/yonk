# Yonk for OpenCode

`yonk.md` is an instructions file that teaches OpenCode to check `yonk who`,
claim symbols with `yonk claim` before editing, and confirm the merge driver is
installed. `opencode.json` loads it through the `instructions` setting and
registers the Yonk MCP server (`yonk mcp`) as a local server, so the agent can
also call `claim` and `who` as tools.

## Install

1. Install Yonk (`npm i -g yonk-cli`, `cargo install yonk`, or the install
   script) and run `yonk setup` in the repository.
2. Copy the instructions file into the project:

   ```bash
   mkdir -p .opencode
   cp integrations/opencode/yonk.md .opencode/yonk.md
   ```

3. Add `.opencode/yonk.md` to the `instructions` array of the project's
   `opencode.json`, and the `yonk` entry of our `mcp` object to its `mcp`
   object (optional, for the MCP tools). If the project has no
   `opencode.json`, copy ours:

   ```bash
   cp integrations/opencode/opencode.json opencode.json
   ```

   OpenCode starts local MCP servers in the project directory, where
   `yonk mcp` finds the repository's claim board.

OpenCode also reads `AGENTS.md`; if you already use the Codex snippet
(`integrations/codex/AGENTS.snippet.md`) there, you can skip these steps.

## Pre-edit radar plugin

Two OpenCode plugins do what the Claude Code and Codex radar hook does (see
[`../README.md`](../README.md#pre-edit-hook-yonk-radar-before-every-edit)):

| OpenCode | Plugin | Hook | Tools checked |
|---|---|---|---|
| 2.x (checked with 2.5.1) | `plugin-v2/yonk-radar.ts` | `ctx.tool.hook("execute.before")` | `edit`, `write` (`input.path`), `patch` (`input.patchText`) |
| 1.x | `plugin/yonk-radar.ts` | `tool.execute.before` | `edit`, `write` (`args.filePath`), `apply_patch` |

OpenCode 2 does not run V1 plugins, so install the one that matches your
OpenCode (`opencode --version`). Both run `yonk radar --json <file>` from the
repository root before an edit. When another worktree, branch or live claim
already changed the file, the plugin throws with radar's message (what
changed, where, and the suggested next step), which fails that tool call and
hands the message to the agent. OpenCode 2 gives GPT models (except gpt-4*
and gpt-oss) `patch` and every other model `edit` and `write`; the plugin
checks all three. The radar logic is shared: the block between
the `radar core` markers is identical in both files, and a test checks it.

- Once per finding: the same edit retried against the same report goes
  through, so the agent is never stuck. `YONK_RADAR_HOOK=always` blocks every
  retry, `YONK_RADAR_HOOK=off` turns the plugin off.
- `YONK_BIN` names the yonk executable (default: `yonk` on PATH).
- Fails open: a missing `yonk`, a radar error or a file outside any git
  repository lets the edit through with a warning (the OpenCode 1 log via
  `client.app.log`; stderr, which is the server log, on OpenCode 2).

Install it for one project (OpenCode 2; for 1.x, copy `plugin/yonk-radar.ts`
instead):

```bash
mkdir -p .opencode/plugins
cp integrations/opencode/plugin-v2/yonk-radar.ts .opencode/plugins/yonk-radar.ts
```

or for every project, in `~/.config/opencode/plugins/`. OpenCode loads plugin
files from these folders at startup; restart OpenCode after copying. Neither
plugin has dependencies: the V2 one default-exports `{ id, setup }`, which is
what `Plugin.define` from `@opencode/plugin` returns, so it needs no
`@opencode/plugin` import. Add `yonk claim` and `yonk who` from the
instructions above so the agent can coordinate when radar blocks an edit
(`yonk setup` keeps the merge driver on).

Tests (Node 22.18+, no build step, a stubbed `yonk` and, for V2, a fake
plugin context):

```bash
node --test integrations/opencode/plugin/yonk-radar.test.mjs \
  integrations/opencode/plugin-v2/yonk-radar.test.mjs
```

An opt-in V2 test runs a real OpenCode 2 (`npm install @opencode/cli`) with a
throwaway HOME and a local mock model, so it needs no account or API key
and works offline. It checks that the real `edit`, `write` and `patch` tools are
blocked. The release workflow runs this check against `@opencode/cli@latest`
before building each Yonk tag, including when OpenCode changes major or minor
version. For a local run, use an absolute path because the test changes directories.

```bash
OPENCODE_TEST_BIN="$PWD"/node_modules/.bin/opencode \
  node --test integrations/opencode/plugin-v2/yonk-radar.test.mjs
```
