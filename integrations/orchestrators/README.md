# Yonk for agent orchestrators

Orchestrators that run several coding agents in parallel give each agent its
own git worktree (or clone). When those branches come back together, Git's
line-based merge reports false conflicts whenever two agents touched the same
file, even in different functions. Yonk's merge driver merges them entity by
entity instead. This folder is the one thing an orchestrator needs to turn it
on: a script to run when a worktree is created.

| File | What it is |
| --- | --- |
| `yonk-worktree.sh` | POSIX `sh` script for macOS and Linux |
| `yonk-worktree.ps1` | PowerShell twin for Windows |
| `yonk-post-checkout.sh` | Git `post-checkout` hook that runs the script when a worktree is created (Claude Squad) |

## Which merges use Yonk

A git merge driver is a command the git program runs. A tool that merges some
other way may read `.gitattributes` and still never run it, without saying so.
This is how each tool brings a branch back, as of January 1, 2027. "Tried"
means we set a driver that writes a file when it is called and looked for the
file.

| Tool | How a branch comes back | Does the driver run? | How we know |
| --- | --- | --- | --- |
| Conductor | A pull request, merged on GitHub ([review and merge](https://www.conductor.build/docs/guides/review-and-merge)) | No for the merge on GitHub. Git commands an agent runs in the workspace: not checked | Docs only. Not tried: closed-source Mac app |
| OpenHands | Its git buttons are prompts to the agent ([source](https://github.com/OpenHands/OpenHands/blob/c9efdf1a65/src/utils/utils.ts#L435-L480)), which runs git in its sandbox; a pull request is merged on the git host | Yes for git commands in a sandbox where `yonk setup` ran; no for the merge on GitHub | Source only, not tried |
| Claude Squad | No merge of its own: it commits and pushes with git and `gh` ([source](https://github.com/smtg-ai/claude-squad/blob/c8164c6117/session/git/worktree_git.go)) | Yes if you merge with git; no if you merge on GitHub | Source only, not tried |
| GitButler | Its own rebase (`but pull`) and merge (`but merge`) through gitoxide ([source](https://github.com/gitbutlerapp/gitbutler/tree/b055964c8b/crates/but-api/src/land)), which runs merge drivers; or a pull request | Yes, if `.gitattributes` is committed or staged, or set up with `--global`: **not** from an uncommitted `.gitattributes`. No for the merge on GitHub | Tried `but pull` and `but merge`, built from `b055964`; not the desktop app |
| Jujutsu | Its own merge code; it does not read `.gitattributes` ([source](https://github.com/jj-vcs/jj/blob/38f6f3d08b/docs/git-compatibility.md)) | **No.** Use `yonk setup --jj`, then `jj resolve --tool yonk` ([guide](../../docs/jj.md)) | Tried `jj new` (a merge) and `jj rebase`, jj 0.48.0 |
| Vibe Kanban | Squash merge with `git merge --squash` when the base branch is checked out, else with libgit2; rebase with git ([source](https://github.com/BloopAI/vibe-kanban/blob/09576b3e65/crates/git/src/lib.rs#L575-L660)) | Yes with git; **no** with libgit2 | Source; tried the two kinds of merge with git and libgit2 1.9.8, not the app |

## What the script does

```bash
integrations/orchestrators/yonk-worktree.sh [DIR]   # DIR defaults to the current directory
```

- Runs `yonk setup` at the top of the worktree: it sets `merge.yonk.name` and
  `merge.yonk.driver` in the repository's git config and writes Yonk's marked
  block to `.gitattributes`.
- **Idempotent.** A second run changes nothing: the config keys are set, not
  added, and the `.gitattributes` block is replaced in place.
- **Claims nothing.** It does not run `yonk claim` or touch claims; agents
  check `yonk who` and claim entities themselves with `yonk claim` when they
  start editing (see the instruction files in `integrations/`).
- **One line of output**, for example
  `yonk: merge driver ready in /work/repo-wt-3`.
- **Fails open.** If `yonk` is not installed, `DIR` is not a git repository or
  `yonk setup` fails, it prints `yonk: skipped merge driver setup in ... (reason)`
  and exits 0, so it never stops the orchestrator from creating the workspace.
  Set `YONK_WORKTREE_STRICT=1` to exit 1 instead.
- `YONK_BIN` overrides the `yonk` executable. No network access.

Yonk itself must be installed where the agents run (`npm i -g yonk-cli`,
`cargo install yonk`, or the install script).

### Why per worktree, and when you can skip it

Linked worktrees share the main repository's `.git/config`, so `merge.yonk.*`
set once covers all of them. `.gitattributes`, however, is a tracked file: a
worktree only sees Yonk's block if it is committed on the branch the worktree
starts from. Two ways to set a repository up:

1. **Once per repository (best).** Run `yonk setup` in the main checkout and
   commit `.gitattributes`. Every new worktree then already has the block, and
   the script just confirms it (it changes no files).
2. **Per worktree.** Run the script from the orchestrator's setup hook. It
   covers repositories where nobody committed the block yet, fresh clones
   (which do not share `.git/config`), and sandboxes that start from a clean
   container. If it writes `.gitattributes`, that change shows up in the
   agent's diff; every branch adds the same block, so merging them is clean.

In the configs below, `yonk-worktree.sh` stands for wherever you keep the
script: a copy committed to the repository (for example
`scripts/yonk-worktree.sh`) or an absolute path on the machine. If Yonk's block
is already committed, `yonk setup` alone works just as well.

## Conductor

Conductor creates a git worktree per workspace and runs the repository's
**setup script** in it before the agent starts. The setup script is set in
the repository's settings in Conductor, or in a `conductor.json` file at the
repository root that is shared with the team:

```json
{
  "scripts": {
    "setup": "sh scripts/yonk-worktree.sh"
  }
}
```

If `conductor.json` already exists, add the command to its existing `setup`
script (for example `"npm install && sh scripts/yonk-worktree.sh"`). The
script runs in the new workspace's directory, which is what
`yonk-worktree.sh` uses by default.

Confidence: the `conductor.json` `scripts.setup` key and the settings-page
setup script are from Conductor's docs as we know them; check the current
docs if the key is rejected.

## OpenHands

OpenHands runs `.openhands/setup.sh` from the repository root each time it
starts working on the repository, inside its sandbox. The sandbox is a fresh
container, so install Yonk there too:

```bash
# .openhands/setup.sh
command -v yonk >/dev/null 2>&1 || npm i -g yonk-cli
sh scripts/yonk-worktree.sh
```

If the repository already has `.openhands/setup.sh`, append the two lines.
`npm i -g` needs network access in the sandbox at setup time; Yonk itself
never uses the network.

Confidence: `.openhands/setup.sh` is OpenHands' documented repository setup
script.

## Claude Squad

Claude Squad (`cs`) gives each session its own git worktree of the repository
you start it in, created with `git worktree add`. It has no setup hook of its
own: its README documents only `~/.claude-squad/config.json` with
`default_program` and `profiles` (each a `name` and the `program` that
launches the agent), and the one proposal for a built-in worktree setup step
(smtg-ai/claude-squad pull request 167, `worktree_setup`) was closed unmerged
in favour of git's own hooks. So there is no Claude Squad config to ship;
use one of these instead.

**1. Once per repository (best).** Claude Squad's worktrees share the
repository's git config, so committing Yonk's `.gitattributes` block covers
every session created after the commit:

```bash
cd your-repo
yonk setup
git add .gitattributes
git commit -m "chore: merge with yonk"
cs
```

**2. Git `post-checkout` hook (for repositories where you cannot commit
`.gitattributes`).** Git runs `post-checkout` in the new worktree after
`git worktree add`, which is how Claude Squad creates every session.
`yonk-post-checkout.sh` acts only on that case (a new checkout, whose
previous HEAD is all zeros) and then runs `yonk-worktree.sh`; on an ordinary
`git checkout` it exits at once. Install it once in the main checkout; linked
worktrees share its hooks:

```bash
cd your-repo
hooks=$(git rev-parse --git-path hooks)
cp /path/to/yonk/integrations/orchestrators/yonk-post-checkout.sh "$hooks/post-checkout"
cp /path/to/yonk/integrations/orchestrators/yonk-worktree.sh "$hooks/yonk-worktree.sh"
chmod +x "$hooks/post-checkout"
cs
```

The hook always exits 0, because git makes its exit status the exit status of
`git worktree add`: a missing `yonk` never stops Claude Squad from creating a
session. If the repository already has a `post-checkout` hook (or sets
`core.hooksPath`, as Husky does), call `yonk-post-checkout.sh "$@"` from the
existing hook instead, and set `YONK_WORKTREE_SCRIPT` if `yonk-worktree.sh`
is not next to it.

**Not recommended: wrapping the profile `program`.** A profile such as
`"program": "sh -c 'sh yonk-worktree.sh; exec claude'"` would run in the
worktree, but Claude Squad decides how to detect the agent's prompts by
comparing `program` with `claude`, `aider` or `gemini`, so a wrapper breaks
prompt detection and auto-yes. Inside a session, Claude Code's own
`SessionStart` hook in `.claude/settings.json` can also run
`sh scripts/yonk-worktree.sh`, but that only covers Claude Code sessions, and
a repository that can commit that file can commit `.gitattributes` (option 1).

Confidence: checked against Claude Squad's README and source (worktrees are
made with `git worktree add` without `--no-checkout`, so `post-checkout`
fires; the test `claude_squad_post_checkout_hook_sets_up_new_worktrees`
replays that command). If Claude Squad adds a setup hook, run
`yonk-worktree.sh` from it.

## Vibe Kanban

Vibe Kanban's company shut down on April 10, 2026
([announcement](https://www.vibekanban.com/blog/shutdown)): its README says it
is sunsetting, and the project goes on under community maintenance.

Vibe Kanban runs each task attempt in its own git worktree. Each project has
a **Setup Script** field in its project settings (next to the dev server and
cleanup scripts); it runs in the attempt's worktree before the coding agent
starts. Put this in it:

```bash
sh /absolute/path/to/yonk-worktree.sh
```

Use `sh scripts/yonk-worktree.sh` instead if you committed the script to the
repository. On Windows, use
`pwsh -File C:\path\to\yonk-worktree.ps1`.

When the base branch isn't checked out anywhere, Vibe Kanban squash-merges
with libgit2, which doesn't run the driver: keep the base branch checked out
(see [the table](#which-merges-use-yonk)).

Confidence: the setup script is a field in the project settings UI; we know
of no config file for it, so there is nothing to commit here.

## Checking it worked

In any worktree:

```bash
git config --get merge.yonk.driver        # yonk merge --marker-size %L %O %A %B %P --theirs-label=%Y
git check-attr merge -- src/index.ts      # src/index.ts: merge: yonk
```

Both only show that the driver is set up. To see that a merge used it, run
`yonk stats` before and after: see
[the guide](../../docs/EMBEDDING.md#check-that-a-merge-used-yonk).

The test `crates/yonk/tests/orchestrator_kit.rs` runs the script twice in a
temporary repository and checks that git config and `.gitattributes` each
hold one Yonk entry.
