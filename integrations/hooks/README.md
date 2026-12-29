# Verify hooks: run affected tests before a PR

These hooks make an agent run `yonk verify` before it publishes work, so a
change that breaks its own tests is caught before the PR, not by CI.

They are the last step of the Yonk workflow: agents still check `yonk who` and
claim symbols with `yonk claim` before editing (see the agent snippets); the
verify hook checks the result before it leaves the machine.

`yonk-verify-hook.sh` does the work for every agent:

1. It acts only on commands that publish work: `git push`, `gh pr create`,
   `gh pr ready`, or an MCP tool named `*create_pull_request`. Everything
   else passes through untouched.
2. `yonk verify --json` selects the tests the change affects (against the
   merge base with `origin/main`, `main` or `master`).
3. If it selects any (or falls back to the full suite), `yonk verify` runs them.
4. On failure the hook exits 2 and prints the failure on stderr: the agent's
   tool call is blocked and the agent sees why. If `yonk verify --json`
   itself fails, the affected tests are unknown, so the call is blocked too.

Settings: `YONK_VERIFY_ARGS="--base develop"` passes flags to `yonk verify`;
`YONK_BIN` picks another binary; `YONK_VERIFY_SKIP=1` bypasses the hook (say
why in the PR). If `yonk` is not installed the hook warns and lets the call
through. Install Yonk with `npm i -g yonk-cli` or `cargo install yonk`, then
run `yonk setup` in the repository.

## Next to `yonk init --agent`

`yonk init --agent` installs Yonk's pre-edit radar hook (`yonk-radar.py`) as a
`PreToolUse` matcher group in `.claude/settings.json` and `.codex/hooks.json`.
The verify hook is a second, separate group in the same files and the same
hook directories, so add it next to the radar group; do not replace the file.
The two never overlap: radar matches edit tools, verify matches publishing
commands, and `yonk init --undo` takes out only its own radar group.

## Claude Code

```bash
mkdir -p .claude/hooks
cp integrations/hooks/yonk-verify-hook.sh .claude/hooks/
```

Merge `claude-code/settings.json` into `.claude/settings.json`: append its
matcher group to the `hooks.PreToolUse` array (it adds one hook on `Bash` and
on MCP `create_pull_request` tools). Claude Code feeds the hook's stderr back
to Claude when it exits 2.

## Codex

```bash
mkdir -p .codex/hooks
cp integrations/hooks/yonk-verify-hook.sh .codex/hooks/
```

Append the matcher group of `codex/hooks.json` to `hooks.PreToolUse` in
`.codex/hooks.json` (copy the file only if you have none yet).

Codex hooks use the same `PreToolUse` event shape and exit-code contract as
Claude Code; on Codex versions where hooks are behind a feature flag, turn it
on in `~/.codex/config.toml` (`[features]` `codex_hooks = true`). The config
has no matcher, because the script itself filters for publishing commands.
If your Codex build has no hooks, use the git hook below: Codex pushes with
`git push`, so it is gated the same way.

## Any agent: git pre-push

```bash
hooks=$(git rev-parse --git-common-dir)/hooks
cp integrations/hooks/yonk-verify-hook.sh integrations/hooks/git/pre-push "$hooks/"
```

git runs `pre-push` before every push and aborts it if the affected tests
fail. Skip it once with `git push --no-verify`.
If you already have a `pre-push` hook, copy only the script and add a line
`"$(dirname "$0")/yonk-verify-hook.sh" --always </dev/null || exit 1` to it.

## Heads-up notes

`yonk init --agent --harness <h>` installs `yonk-headsup.py` beside
`yonk-radar.py` for Claude Code, Codex, Cursor and Grok Build. Each harness's
`hooks/headsup.json` shows the registrations. Successful edits start
`yonk headsup scan` in the edited worktree in the background. Before the next
tool call (or prompt in Claude Code and Codex), the hook delivers pending
notes as context. Empty queues and failures produce no output.

Set `YONK_BIN` to select the executable or `YONK_HEADSUP_HOOK=off` to
disable these hooks. Add `--undo` to the install command to remove them.

## Conflict summaries

`yonk init --agent` installs a Bash PostToolUse hook for Claude Code and Codex.
After Git merges, pulls, rebases and cherry-picks, `yonk sync` or equivalent
`jj` commands, `yonk conflicts --from-hook` adds a short list of unresolved
files and functions plus a next step to agent context. It leaves packets
untouched and prints nothing when no conflicts remain. Remove it with
`yonk init --agent --undo`.
