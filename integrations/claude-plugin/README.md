# Yonk plugin for Claude Code

[Yonk](https://github.com/kaiserarg/yonk) is a semantic git merge driver for
parallel AI coding agents: it merges function by function, so two agents that
edit different functions of one file stop getting false conflicts. Its claim
board lets each agent say which functions it is about to edit, so they avoid
editing the same one.

This plugin bundles four parts:

| Part | What it does |
| --- | --- |
| Skill `yonk` | Tells Claude to run `yonk who` before editing, `yonk claim` what it will change, and release claims when done. |
| MCP server `yonk` | Runs `yonk mcp` (stdio) with the `claim` and `who` tools. |
| Radar hook | At session start and before each prompt, prints live claims held by other agents (silent when there are none or yonk is not installed). |
| Per-edit radar hook | Before each edit (`PreToolUse`), runs `yonk who --from-hook` and tells Claude about live claims other agents hold on that file. It never blocks the edit and is silent when there are none or yonk is not installed. |

## Requirements

The plugin calls the `yonk` binary; install it first:

```bash
cargo install yonk        # or: npm install -g yonk-cli
```

Then, once per repository, register the merge driver:

```bash
yonk setup
```

## Install

Once the plugin is listed in the official Claude plugin directory:

```text
/plugin install yonk@claude-plugins-official
```

Or load it straight from a checkout of this repository:

```bash
claude --plugin-dir integrations/claude-plugin
```

## Use

Give each agent its own worktree or set `YONK_AGENT`. Before editing, the agent
runs `yonk who src/api.ts` and then `yonk claim src/api.ts::handleLogin`; when
the change is merged it runs `yonk claim --release`.

The skill in `skills/yonk/SKILL.md` is a copy of
`integrations/claude-code/skills/yonk/SKILL.md`; a test keeps the two identical.

License: Apache-2.0.
