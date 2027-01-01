# Yonk integrations

Ready-made files that teach coding agents to use Yonk. Every integration
assumes Yonk is installed (`npm i -g yonk-cli`, `cargo install yonk --version 0.0.1-beta.1`, or the
install script) and that `yonk setup` has registered the merge driver in the
repository.

| Folder | Harness | What it ships |
| --- | --- | --- |
| `claude-code/` | Claude Code | Skill (`skills/yonk/SKILL.md`) and pre-edit hook (`hooks/`) |
| [`claude-plugin/`](claude-plugin/README.md) | Claude Code (as a plugin) | Plugin bundling the skill, the `yonk mcp` server and radar hooks; `claude --plugin-dir integrations/claude-plugin` |
| `codex/` | Codex | `AGENTS.md` snippet and pre-edit hook (`hooks/`) |
| `cursor/` | Cursor | Project rule, MCP config and pre-edit hook (`hooks/`, provisional fields) |
| `opencode/` | OpenCode | Instructions file and `opencode.json` |
| [`grok-build/`](grok-build/README.md) | Grok Build | Pre-edit hook (`hooks/`), provisional |
| `agents-md/` | Any agent that reads `AGENTS.md` | Generic snippet |
| [`orchestrators/`](orchestrators/README.md) | Conductor, OpenHands, Claude Squad, Vibe Kanban | Worktree setup hook (`yonk-worktree.sh`, `.ps1`) |

To start each session with a brief of the checkout, see
[Session-start hook: `yonk orient`](#session-start-hook-yonk-orient).
To install by hand, harness by harness, see [Install by hand, per harness](#install-by-hand-per-harness).

## One command: `yonk init --agent`

`yonk init --agent` does all of the below for you. It registers the merge
driver (like `yonk setup`), detects which harnesses the repository is set up
for from their config files (`.claude/`, `CLAUDE.md` or `.mcp.json`; `.codex/`
or `AGENTS.md`; `.cursor/` or `.cursorrules`; `opencode.json` or `.opencode/`;
`.grok/`), installs the files in this folder for each, and prints a JSON
receipt with the command that undoes it. It only adds or removes Yonk's own
entry in config files you already have, a second run changes nothing, and
`--dry-run` shows the plan. `--harness <name>` picks harnesses by hand. It
installs only what is documented here: the pre-edit hook for Claude Code,
Codex, Gemini CLI and Cursor (Cursor's payload fields are provisional), a provisional
pre-edit hook for Grok Build (see [Grok Build](#grok-build-provisional)), the
drift radar hook (`yonk dupes --from-hook`) for Claude Code, Codex and,
provisionally, Grok Build, and no user-global config (for
Codex's MCP server it prints `codex mcp add yonk -- yonk mcp` instead).
If the merge driver was already there (from `yonk setup`, or a committed
`.gitattributes` block), the receipt says `merge_driver_preexisting` and its
undo command adds `--keep-merge-driver`, so undoing `yonk init` keeps it.
Who installed it is kept in git config (`merge.yonk.installedBy`), so a repeat
`yonk init` still treats a driver it installed itself as its own to undo
(`merge_driver_installed_by` in the receipt).

The instruction files tell the agent to run `yonk who` and `yonk claim` before
editing. A pre-edit hook goes further: the harness runs `yonk radar` itself
before every edit, so the agent hears about a collision even when it forgot to
look.
For Claude Code, `yonk init --agent` also adds the post-edit auto-claim hook
([`claude-code/hooks/autoclaim.json`](claude-code/hooks/autoclaim.json)) to
`.claude/settings.json`: after every edit, `yonk claim --auto --from-hook`
claims the functions the agent just changed, so the other agents' radar warns
them even when nobody ran `yonk claim`. It is silent and always exits 0.
It also adds the pre-edit drift radar hook
([`claude-code/hooks/dupes.json`](claude-code/hooks/dupes.json)):
before every edit, `yonk dupes --from-hook` checks whether the edit adds a
function that is structurally the same as one already in this worktree, another
worktree or a local branch, and if so tells the agent where it is so it can
reuse it instead of writing a copy. It never blocks an edit, prints nothing when
there is no match, and `YONK_DUPES_HOOK=off` turns it off.

## Install by hand, per harness

Prefer to see each step, or to install for one harness only? Every harness
gets the same three layers:

1. **The merge driver** (`yonk setup`), which every agent that runs `git`
   uses with no further setup.
2. **Instructions** (a skill, rule or `AGENTS.md` snippet) that teach the agent
   to check `yonk who` and claim symbols with `yonk claim` before editing.
3. **The MCP server** (`yonk mcp`), so the agent can call `claim` and `who` as
   tools instead of shelling out. See [`docs/mcp.md`](../docs/mcp.md).

Step 1 is the same for all of them:

```bash
npm i -g yonk-cli          # or: cargo install yonk --version 0.0.1-beta.1, or the install script
cd your-repo
yonk setup                 # git config + .gitattributes; add --global for all repos
```

Check it with `git config --get merge.yonk.driver`. Give each parallel agent
its own worktree, or set `YONK_AGENT` to a stable id per agent, so their claims
stay apart.

| Harness | Instructions | MCP server |
| --- | --- | --- |
| Claude Code | skill: [`claude-code/skills/yonk/SKILL.md`](claude-code/skills/yonk/SKILL.md) | `claude mcp add yonk -- yonk mcp` |
| Codex | [`codex/AGENTS.snippet.md`](codex/AGENTS.snippet.md) | `codex mcp add yonk -- yonk mcp` |
| Cursor | [`cursor/rules/yonk.mdc`](cursor/rules/yonk.mdc) | [`cursor/mcp.json`](cursor/mcp.json) |
| OpenCode | [`opencode/yonk.md`](opencode/yonk.md) | `mcp` entry in [`opencode/opencode.json`](opencode/opencode.json) |
| Any `AGENTS.md` reader | [`agents-md/AGENTS.snippet.md`](agents-md/AGENTS.snippet.md) | see [`docs/mcp.md`](../docs/mcp.md) |

### Install in Claude Code

1. Merge driver: `yonk setup` (step 1).
2. Skill: copy it into the project, so every Claude Code session in the repo
   loads it when it is about to edit code:

   ```bash
   mkdir -p .claude/skills/yonk
   cp integrations/claude-code/skills/yonk/SKILL.md .claude/skills/yonk/SKILL.md
   ```

   Or copy it to `~/.claude/skills/yonk/SKILL.md` to use it in every repository.
3. MCP server, from the repository root:

   ```bash
   claude mcp add yonk -- yonk mcp                   # just you
   claude mcp add --scope project yonk -- yonk mcp   # writes .mcp.json for the team
   ```

4. Optional: the pre-edit hook (see [Claude Code](#claude-code) below).

### Install in Codex

1. Merge driver: `yonk setup` (step 1).
2. Instructions: append the snippet to the repository's `AGENTS.md` (or to
   `~/.codex/AGENTS.md` for all your projects):

   ```bash
   cat integrations/codex/AGENTS.snippet.md >> AGENTS.md
   ```

3. MCP server: `codex mcp add yonk -- yonk mcp`, or in `~/.codex/config.toml`:

   ```toml
   [mcp_servers.yonk]
   command = "yonk"
   args = ["mcp"]
   ```

4. Optional: the pre-edit hook (see [Codex](#codex) below).

Details: [`codex/README.md`](codex/README.md).

### Install in Cursor

1. Merge driver: `yonk setup` (step 1).
2. Rule: copy it into the project and commit it.

   ```bash
   mkdir -p .cursor/rules
   cp integrations/cursor/rules/yonk.mdc .cursor/rules/yonk.mdc
   ```

3. MCP server: copy the project config (or add its `yonk` entry to the
   `mcpServers` object of the `.cursor/mcp.json` you already have). Keep it in
   the project config, not `~/.cursor/mcp.json`, so the server starts in the
   repository; for a global entry use `yonk mcp --repo <path>`.

   ```bash
   cp integrations/cursor/mcp.json .cursor/mcp.json
   ```

Details: [`cursor/README.md`](cursor/README.md).

### Install in OpenCode

1. Merge driver: `yonk setup` (step 1).
2. Instructions: copy the file into the project:

   ```bash
   mkdir -p .opencode
   cp integrations/opencode/yonk.md .opencode/yonk.md
   ```

3. Instructions and MCP server: add `".opencode/yonk.md"` to the
   `instructions` array of the project's `opencode.json`, and our `mcp.yonk`
   entry to its `mcp` object. If the project has no `opencode.json`, copy
   ours:

   ```bash
   cp integrations/opencode/opencode.json opencode.json
   ```

   OpenCode starts local MCP servers in the project directory, where
   `yonk mcp` finds the repository's claim board. OpenCode also reads
   `AGENTS.md`, so the Codex snippet works too.

4. Pre-edit radar (optional): copy the plugin, which runs `yonk radar`
   before each edit and blocks one that clashes:

   ```bash
   mkdir -p .opencode/plugins
   cp integrations/opencode/plugin/yonk-radar.ts .opencode/plugins/yonk-radar.ts
   ```

Details: [`opencode/README.md`](opencode/README.md).

### Other agents

Any agent that reads `AGENTS.md` can use the generic snippet:
`cat integrations/agents-md/AGENTS.snippet.md >> AGENTS.md`. Any MCP client can
start the server with the command `yonk mcp` in the repository root; see
[`docs/mcp.md`](../docs/mcp.md).

## Session-start hook: `yonk orient`

An agent usually starts a session with `git status`, `git log` and
`git diff --stat` to learn where it is. `yonk orient` prints the same picture
in about 150 tokens: branch and short `HEAD`, how far it is ahead of and
behind its upstream, each changed file with its changed functions, the
untracked count, other agents' live claims on those files, open conflict
packets and the last 5 commit subjects. It is read-only and local (no
network).

Run it from the harness's session-start hook and its output becomes the
agent's first context, so the agent knows where it stands before it reads
any instructions. The instruction files above already tell the agent to run
`yonk orient` at the start of a session; the hook just does it for them.

```text
main 1a2b3c4, up: ahead 1, behind 1
M src/a.ts  ~foo +baz
U src/b.py  !hello
untracked: 1
claim: src/a.ts::foo  agent-2 replace
packet: src/b.py  (yonk conflicts src/b.py)
log:
  1a2b3c4 main: change hello
```

The Claude Code and Codex configs run the same command:

```bash
yonk orient --budget 300 2>/dev/null || true
```

- `--budget 300` caps the brief at about 300 tokens on a very dirty tree; the
  last line then says how many lines were cut.
- `2>/dev/null || true` makes it fail open: with no `yonk` on `PATH`, or
  outside a git repository, the hook prints nothing and exits 0, so it never
  gets in the way of a session.

Gemini CLI and Cursor expect JSON from a session-start hook, not plain text, so
their configs run `yonk orient --from-hook gemini` or
`yonk orient --from-hook cursor` (also `2>/dev/null || true`), which puts the
brief in that JSON. They pass no `--budget`: the answer is one line of JSON.

It adds context to every session, so it is opt-in: `yonk init --agent`
installs it only with `--orient-hook` (Claude Code, Codex, Cursor and Gemini
CLI; the flag implies `--agent`), and `yonk init --agent --undo` removes it again:

```bash
yonk init --orient-hook
```

Or add it by hand, as below.

| Harness | Config | Event, matcher | How the output reaches the agent | Status |
| --- | --- | --- | --- | --- |
| Claude Code | [`claude-code/hooks/orient.json`](claude-code/hooks/orient.json), into `.claude/settings.json` | `SessionStart`, `startup\|resume\|clear\|compact` | stdout of a `SessionStart` hook that exits 0 is added to Claude's context | Confirmed (https://code.claude.com/docs/en/hooks) |
| Codex | [`codex/hooks/orient.json`](codex/hooks/orient.json), into `.codex/hooks.json` | `SessionStart`, `startup\|resume\|clear` | plain-text stdout of a `SessionStart` hook is added as extra developer context | Confirmed (https://developers.openai.com/codex/hooks) |
| Gemini CLI | [`gemini-cli/hooks/orient.json`](gemini-cli/hooks/orient.json), into `.gemini/settings.json` | `SessionStart`, no matcher | the hook answers in JSON, with the brief in `hookSpecificOutput.additionalContext` | Runs only in a folder you have trusted |
| Cursor | [`cursor/hooks/orient.json`](cursor/hooks/orient.json), into `.cursor/hooks.json` | `sessionStart` | the hook answers in JSON, with the brief in `additional_context` | Provisional: users report Cursor versions that accept the field but never show it to the agent |
| Grok Build, OpenCode | none shipped | | | The instruction file tells the agent to run `yonk orient` itself |

### Claude Code

Merge the `hooks` object of
[`claude-code/hooks/orient.json`](claude-code/hooks/orient.json) into
`.claude/settings.json` (shared with the team) or
`.claude/settings.local.json` (just you): append its matcher group to
`hooks.SessionStart`, next to any you already have. The matcher covers a new
session, a resumed one, `/clear` and a compaction, so the brief is back in
context after each. Run `/hooks` in Claude Code to check that it is
registered.

The [Claude Code plugin](claude-plugin/README.md) has its own session-start
radar hook (live claims only); the two can run side by side.

### Codex

Merge the `hooks` object of [`codex/hooks/orient.json`](codex/hooks/orient.json)
into `.codex/hooks.json` (append its group to `hooks.SessionStart`), or copy it
if the project has none:

```bash
cp integrations/codex/hooks/orient.json .codex/hooks.json
```

Then run `/hooks` in Codex and trust the hook: Codex runs a new or changed
project hook only after you review it.

### Gemini CLI

Merge the `hooks` object of
[`gemini-cli/hooks/orient.json`](gemini-cli/hooks/orient.json) into
`.gemini/settings.json` (append its group to `hooks.SessionStart`), or copy it
if the project has no settings file:

```bash
cp integrations/gemini-cli/hooks/orient.json .gemini/settings.json
```

The group has no `matcher`, because Gemini CLI compares it as an exact string
for session events, and its `timeout` is in milliseconds. Gemini CLI ignores
project hooks in a folder you have not trusted, and warns before it runs a new
or changed one ([details](gemini-cli/README.md#session-start-hook)).

### Cursor

Append the entry of
[`cursor/hooks/orient.json`](cursor/hooks/orient.json) to `hooks.sessionStart`
in `.cursor/hooks.json`, or copy the file if the project has none:

```bash
cp integrations/cursor/hooks/orient.json .cursor/hooks.json
```

If the brief does not appear in a session, the agent can run `yonk orient`
itself.

## Agent orchestrators

Running several agents in parallel through Conductor, OpenHands, Claude Squad
or Vibe Kanban? Each agent gets its own worktree, and the merge driver has to
be on in every one of them. [`orchestrators/README.md`](orchestrators/README.md)
has a script to run when a worktree is created (`yonk-worktree.sh`, with a
PowerShell twin), the setup hook config for each of those tools, and which of
their merges run the driver at all.

## Pre-edit hook: `yonk radar` before every edit

`claude-code/hooks/yonk-radar.py` is the hook script (Codex, Cursor, Grok
Build and Gemini CLI use the same file; OpenCode, which has plugins instead of hook configs,
gets the same check and message from `opencode/plugin/yonk-radar.ts`; Python
3.8+, standard library only). It reads the harness's pre-tool-use payload on stdin; when the
tool is an edit or write tool, it runs `yonk radar --json <file>` from the
repository root. If another local worktree, branch or live claim already
changed that file, the script exits 2, which blocks the edit, and prints on
stderr (which the harness hands back to the agent):

- what changed: each entity, with the other side's version;
- where: the branch, the worktree and the agent, and whether it is uncommitted;
- the suggested next step: merge main or rebase (when main moved), claim with
  `yonk claim` and coordinate (when another agent is editing or has claimed
  it), or wait for the other branch to land and then merge main.

Example:

```text
yonk radar: src/a.ts is changed elsewhere; coordinate before editing.

  modified function foo on agent/alpha (/work/alpha) by agent-alpha
    | export function foo() {
    |   return 10;
    | }

Suggested next step:
  - agent/alpha changed function foo: if your edit overlaps, claim and coordinate with agent-alpha (`yonk who`, `yonk claim`), or wait until agent/alpha lands and merge main first.
```

Behaviour worth knowing:

- **Once per finding.** Radar checks the whole file, and Yonk merges edits to
  different functions of one file cleanly, so the block is a heads-up. When
  the agent retries the edit and the report has not changed, the hook lets it
  through. A new or changed finding blocks again. Set `YONK_RADAR_HOOK=always`
  to block every retry, or `YONK_RADAR_HOOK=off` to turn the hook off. The
  findings already shown are kept in `.git/yonk/radar-hook-seen` (per worktree).
- **Fails open.** A malformed payload, a file outside a git repository, a
  missing `yonk` binary or a radar error never blocks an edit; the hook prints
  a note on stderr and exits 0.
- **Local only.** Radar reads local worktrees, branches and claims; it never
  touches the network.
- `YONK_BIN` overrides the `yonk` executable the hook runs.

### Hook formats, as documented

Each config follows the harness's current hook docs (rechecked 2026-12-13).
"Unconfirmed" means the docs do not say it; the script then reads the
best-known field and lets any other payload through silently.

| Harness | Config | Event, matcher | File field | Block | Status |
| --- | --- | --- | --- | --- | --- |
| Claude Code | `.claude/settings.json`, `hooks.PreToolUse[].hooks[]` (`type: "command"`, `timeout` in s) | `PreToolUse`, `Edit\|MultiEdit\|Write\|NotebookEdit` | `tool_input.file_path`; `notebook_path` for `NotebookEdit` | exit 2, stderr to Claude | Confirmed (https://code.claude.com/docs/en/hooks, `file_path` in https://code.claude.com/docs/en/hooks-guide); `MultiEdit` and `notebook_path` not shown on those pages |
| Codex | `.codex/hooks.json`, same nesting, `statusMessage` | `PreToolUse`, `apply_patch` | patch text in `tool_input.command` | exit 2, stderr reason | Confirmed (https://developers.openai.com/codex/hooks) |
| Cursor | `.cursor/hooks.json`, `version: 1`, flat `preToolUse[]` entries (`command`, `matcher`, `timeout` in s) | `preToolUse`, `Write\|Delete` | `tool_input.file_path` | exit 2 or `permission: "deny"` with `agent_message` | Envelope confirmed (https://cursor.com/docs/agent/hooks, now served from https://docs.grok.com/build/agents-window/hooks); the file field is **unconfirmed** |
| Grok Build | `.grok/hooks/*.json`, same nesting as Claude Code; default `PreToolUse` timeout 5 s, so ours sets 30 | `PreToolUse`, `search_replace\|hashline_edit\|write\|edit\|apply_patch` (every Grok tool set) | `toolInput.file_path`; `filePath` for `edit`; patch text in `toolInput.patch` for `apply_patch` | exit 2 or `{"decision": "deny", "reason"}` | Envelope confirmed (https://docs.grok.com/build/features/hooks); tool names and fields from Grok Build's source ([`grok-build/README.md`](grok-build/README.md)) |

### Claude Code

Claude Code runs `PreToolUse` hooks before a tool call. The payload carries
`tool_name`, `tool_input.file_path` (`Edit`, `MultiEdit`, `Write`) or
`tool_input.notebook_path` (`NotebookEdit`) and `cwd`; exit code 2 blocks the
call and shows stderr to Claude.

1. Copy the script into the project:

   ```bash
   mkdir -p .claude/hooks
   cp integrations/claude-code/hooks/yonk-radar.py .claude/hooks/yonk-radar.py
   ```

2. Merge the `hooks` object of `integrations/claude-code/hooks/settings.json`
   into `.claude/settings.json` (shared with the team) or
   `.claude/settings.local.json` (just you). If the project has no settings
   file yet, copy it:

   ```bash
   cp integrations/claude-code/hooks/settings.json .claude/settings.json
   ```

   The matcher is `Edit|MultiEdit|Write|NotebookEdit`, and the command finds
   the script through `$CLAUDE_PROJECT_DIR`. Run `/hooks` in Claude Code to
   check that it is registered.

### Codex

Codex runs `PreToolUse` hooks from a trusted project's `.codex/hooks.json`
(documented at https://developers.openai.com/codex/hooks). It edits files
through its `apply_patch` tool: the hook fires before it with `tool_name`
`apply_patch`, the patch in `tool_input.command`, and `cwd`. The script reads
the files from the patch's `*** Add File:`, `*** Update File:`,
`*** Delete File:` and `*** Move to:` lines (the grammar in
https://github.com/openai/codex/blob/main/codex-rs/apply-patch/src/parser.rs).
Exit code 2 with the reason on stderr blocks the call.

1. Copy the script into the project:

   ```bash
   mkdir -p .codex/hooks
   cp integrations/claude-code/hooks/yonk-radar.py .codex/hooks/yonk-radar.py
   ```

2. Merge the `hooks` object of `integrations/codex/hooks/hooks.json` into
   `.codex/hooks.json`, or copy it if the project has none:

   ```bash
   cp integrations/codex/hooks/hooks.json .codex/hooks.json
   ```

   The matcher is `apply_patch`, and the command finds the script from the git
   root (`$(git rev-parse --show-toplevel)`), as the Codex docs recommend,
   because Codex may start in a subdirectory.

3. Run `/hooks` in Codex and trust the hook: Codex runs a new or changed
   project hook only after you review it.

4. Optional: the drift radar hook
   ([`codex/hooks/dupes.json`](codex/hooks/dupes.json)). Before each
   `apply_patch`, `yonk dupes --from-hook` works out the text of every file the
   patch adds or updates (applying its hunks as Codex does) and, when a new or
   changed function looks like one that already exists in this worktree,
   another worktree or a local branch, tells Codex where it is through
   `hookSpecificOutput.additionalContext` and `systemMessage`, which the Codex
   hook docs list as supported for `PreToolUse`. It never blocks the patch
   and is silent otherwise; `YONK_DUPES_HOOK=off` turns it off. Merge its
   `PreToolUse` group into `.codex/hooks.json` next to the radar's, and trust
   it with `/hooks`. `yonk init --agent` installs it with the radar hook.

### Gemini CLI

Gemini CLI runs `BeforeTool` hooks from `.gemini/settings.json`. `yonk init`
copies the script to `.gemini/hooks/yonk-radar.py` and adds the group of
[`gemini-cli/hooks/settings.json`](gemini-cli/hooks/settings.json) (matcher
`write_file|replace`); see [`gemini-cli/README.md`](gemini-cli/README.md#pre-edit-hook).

### Cursor (provisional)

Cursor runs `preToolUse` hooks from `.cursor/hooks.json`
(https://cursor.com/docs/agent/hooks). Copy the script to
`.cursor/hooks/yonk-radar.py` and the entry of
`integrations/cursor/hooks/hooks.json` (matcher `Write|Delete`) into
`.cursor/hooks.json`. Cursor does not yet document which `tool_input` field
names the edited file, so the script reads provisional fields (the table in
[`cursor/README.md`](cursor/README.md#pre-edit-hook-provisional)) and lets
every other Cursor payload through silently.

### Grok Build (provisional)

Grok Build runs `PreToolUse` hooks from `.grok/hooks/*.json` and denies on
exit 2 (https://docs.grok.com/build/features/hooks). Its public docs give the
camelCase payload envelope (`toolName`, `toolInput`, `cwd`, `sessionId`) but
not its edit tool names or `toolInput` fields; those were confirmed in Grok
Build's source and bundled hook guide (bead yonk-fd4k; sources in
[`grok-build/README.md`](grok-build/README.md)): `search_replace`,
`hashline_edit` and `write` name the file in `toolInput.file_path`, `edit` in
`toolInput.filePath`, and `apply_patch` carries a Codex patch in
`toolInput.patch`. Every payload also carries snake_case copies (`tool_name`,
`tool_input`), so the script recognises Grok Build by `toolName`. Grok Build
hands the model only the deny `reason`, clipped to 256 characters (stderr
goes to its log), so the script answers with a one-line summary that points
at `yonk radar <path>`. The table is `GROK_EDIT_FIELDS` in the script; a
payload it does not recognise lets the edit through silently.

```bash
mkdir -p .grok/hooks
cp integrations/claude-code/hooks/yonk-radar.py .grok/hooks/yonk-radar.py
cp integrations/grok-build/hooks/yonk.json .grok/hooks/yonk.json
```

The drift radar hook ([`grok-build/hooks/dupes.json`](grok-build/hooks/dupes.json))
runs `yonk dupes --from-hook` before `search_replace`, `write`, `edit` and
`apply_patch`, reading the same `toolInput` fields. `hashline_edit` addresses
lines by hash, so the hook cannot work out its result and skips it. It
answers like it does for Claude Code, with
`hookSpecificOutput.additionalContext`, which Grok Build hands the model after
the call; it never blocks and always exits 0. Install it with
`cp integrations/grok-build/hooks/dupes.json .grok/hooks/yonk-dupes.json`. Grok Build
also runs the Claude Code hooks in `.claude/settings.json`; when both copies
see one edit, the first marks the call and the other stays silent, so the
agent is warned once
([details](grok-build/README.md#drift-radar-hook-provisional)).

### Until the provisional fields are confirmed

Both provisional hooks let a payload they do not recognise through, so the
instruction files in `cursor/` and `agents-md/` still tell agents to run `yonk radar <path>::<symbol>` themselves before
editing. The script is harness-neutral apart from reading the payload
(`edited_paths` in `yonk-radar.py`), so a harness with a confirmed format
needs only a payload adapter, a config file and a test case.
