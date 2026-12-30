# Run four coding agents in parallel worktrees with Yonk

Four agents, four git worktrees, one repository. Each agent adds a function to
the same file. Plain git conflicts on three of the four merges; Yonk merges all
four cleanly, because it merges function by function instead of line by line.
This takes about five minutes.

You need `git` and Yonk:

```bash
npm i -g yonk-cli      # or: cargo install yonk --version 0.0.1-beta.1
yonk --version
```

## See it first, without any agent (30 seconds)

[`parallel-agents.sh`](parallel-agents.sh) runs every step below with scripted
edits in place of agents, in a temp directory, and prints the verdict:

```bash
bash docs/guides/parallel-agents.sh            # or pass a directory: ... /tmp/demo
```

```text
== 6. Plain git: merge the four branches in a clone without Yonk
plain git: agent/tax merged cleanly
plain git: agent/discount CONFLICTS in src/cart.ts
plain git: agent/shipping CONFLICTS in src/cart.ts
plain git: agent/total CONFLICTS in src/cart.ts

== 7. Yonk: merge the four branches into main
yonk: agent/tax merged cleanly
yonk: agent/discount merged cleanly
yonk: agent/shipping merged cleanly
yonk: agent/total merged cleanly
...
RESULT yonk=clean plain-git=conflict
```

The rest of this guide does the same by hand, with real agents.

## 1. Install Yonk in the repository

In your repository, on `main`:

```bash
yonk setup
git add .gitattributes
git commit -m "chore: merge with Yonk"
```

`yonk setup` registers the merge driver in `.git/config` and adds a block to
`.gitattributes` that routes TypeScript, JavaScript, Python and Go files (and
lockfiles and changelogs) to it. Worktrees share `.git/config`, so one
`yonk setup` covers all of them; commit `.gitattributes` **before** you create
the worktrees, so every branch carries it.

To also install the agent side (instructions, MCP server, and for Claude Code
and Codex a pre-edit hook), use `yonk init` instead, with the harness you use:

```bash
yonk init --harness claude-code    # or: codex, cursor (repeatable)
yonk init --agent --dry-run        # detect harnesses and show the plan
```

It prints a JSON receipt of what it changed and the command that undoes it.
Commit the files it creates so every worktree gets them. Per harness:

| Harness | What `yonk init --harness <name>` installs |
| --- | --- |
| `claude-code` | `.claude/skills/yonk/SKILL.md`, the radar hook in `.claude/hooks/` and `.claude/settings.json`, and `.mcp.json` |
| `codex` | the Yonk block in `AGENTS.md` and the radar hook in `.codex/hooks/` and `.codex/hooks.json`; for the MCP server run `codex mcp add yonk -- yonk mcp` |
| `cursor` | `.cursor/rules/yonk.mdc` and `.cursor/mcp.json` |

## 2. Create four worktrees

One worktree and one branch per agent, next to the repository:

```bash
for a in tax discount shipping total; do
  git worktree add "../agent-$a" -b "agent/$a"
done
git worktree list
```

## 3. Start the agents

Give each agent its own worktree and its own task. The prompt below is the
same for every harness; only the task changes:

> Add an exported function `tax(items, rate)` to `src/cart.ts` that returns
> the tax on `subtotal(items)`. Before editing, run `yonk who`, then
> `yonk claim src/cart.ts::tax`. Commit on this branch when done, then run
> `yonk claim --release`.

Set `YONK_AGENT` so claims carry a readable name instead of the worktree path.

**Claude Code**, one terminal per worktree:

```bash
cd ../agent-tax && YONK_AGENT=agent-tax claude "<the prompt above>"
```

With `yonk init --harness claude-code` the skill teaches Claude to claim before
editing, and the radar hook runs `yonk radar` before every edit, so Claude
hears about another worktree's change to the same file even if it forgot to
look.

**Codex**, one terminal per worktree:

```bash
cd ../agent-tax && YONK_AGENT=agent-tax codex "<the prompt above>"
```

Codex reads the Yonk block in `AGENTS.md` and runs `yonk who` and `yonk claim`
itself. The radar hook in `.codex/hooks.json` runs `yonk radar` before each
`apply_patch`; run `/hooks` in Codex once and trust it (see
`integrations/README.md`).

**Cursor**: open each worktree as its own window (`cursor ../agent-tax`) and
paste the prompt into the agent panel. The rule in `.cursor/rules/yonk.mdc`
and the MCP server in `.cursor/mcp.json` give it the same claim and who
commands, as shell commands or as MCP tools. Cursor has no pre-edit hook yet,
so the rule tells the agent to run `yonk radar` itself.

## 4. Watch the claim board

Claims live in the repository's shared git directory, so every worktree sees
every claim. From any of them:

```bash
yonk who
```

```text
src/cart.ts::tax  agent-tax on agent/tax  (expires in 120m)
src/cart.ts::discount  agent-discount on agent/discount  (expires in 120m)
src/cart.ts::shipping  agent-shipping on agent/shipping  (expires in 120m)
src/cart.ts::total  agent-total on agent/total  (expires in 120m)
```

A second agent that tries `yonk claim src/cart.ts::tax` gets `overlap:` lines,
exit code 4 and no claim, so it picks other work. Before editing, an agent can
also ask whether another worktree or branch already changed what it is about to
touch:

```bash
yonk radar src/cart.ts::discount     # exit 0: clear; exit 2: changed elsewhere
```

## 5. Plain git first: see the conflict

When the agents have committed, look at what plain git would do with their
branches. A clone does not copy `.git/config`, so the merge driver is not
registered there and git falls back to its own line merge. From the main
repository:

```bash
git clone -q . ../plain && cd ../plain
git merge --no-edit origin/agent/tax         # clean
git merge --no-edit origin/agent/discount    # CONFLICT (content): Merge conflict in src/cart.ts
git diff                                     # both functions, between conflict markers
cd - && rm -rf ../plain
```

Git sees four edits to the same lines at the end of `src/cart.ts`, so every
merge after the first one conflicts, even though no two agents touched the
same function.

## 6. Merge the branches back with Yonk

In the main repository, on `main`:

```bash
for a in tax discount shipping total; do
  git merge --no-edit "agent/$a"
done
```

All four merge cleanly: each branch added a different function, and Yonk keeps
all of them.

Conflicts that Yonk still leaves are real: two agents changed the same
function. Resolve those by reading both sides.

## Clean up

```bash
for a in tax discount shipping total; do
  git worktree remove "../agent-$a" && git branch -d "agent/$a"
done
yonk stats          # how many merges Yonk resolved on this machine
```

To remove Yonk from the repository: `yonk setup --uninstall` (or the `undo`
command from `yonk init`'s receipt).
