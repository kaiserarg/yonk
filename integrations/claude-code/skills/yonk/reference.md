# Yonk command and coordination reference

[Yonk](https://github.com/kaiserarg/yonk) is a semantic merge driver: it merges
function by function, so two agents editing different functions in one file do
not conflict. Claims are a local board that tells other agents what you are
about to edit, so you can avoid editing the same function at the same time.

## Steps

1. **Check the merge driver once per checkout.** If
   `git config --get merge.yonk.driver` prints nothing, run `yonk setup`.
2. **Set a stable agent id.** Export `YONK_AGENT` (for example your task or
   branch name) so your claims survive across shells, or run
   `yonk claim --agent <id> ...` each time. Without either, the worktree path
   is used.
3. **Look before you edit.** Run `yonk who` to list live claims, or
   `yonk who src/api.ts` (or `yonk who src/api.ts::handleLogin`) for one file
   or symbol. Use `yonk who --json` when you want to parse the result.
4. **Claim what you will change**, as narrowly as you can:
   ```bash
   yonk claim src/api.ts::handleLogin        # one function, class or method
   yonk claim src/api.ts src/db.ts::connect  # several targets at once
   yonk claim src/big_refactor.ts --ttl 4h   # whole file, longer lease
   ```
   A claim lives for 2 hours by default; change it with `yonk claim --ttl 30m`
   (or `1d`). Claim again to renew it if your work runs longer.
5. **Release when done**, once your change is merged or abandoned:
   `yonk claim --release` drops all of your claims, and
   `yonk claim --release src/api.ts::handleLogin` drops just that one.

## When another agent holds a claim

`yonk claim` exits with code 4 and prints `overlap:` lines naming the other
agent, its branch and when its claim expires. Nothing is claimed. Then:

- Prefer other work: a different function, file or task.
- If you must touch the same code, narrow your claim to a symbol that does not
  overlap, or wait for the claim to expire or be released (check with `yonk who`).
- Do not run `yonk claim --force` unless a person tells you to; it claims
  anyway and you will likely produce a real conflict.

**At the start of a session**, run `yonk orient` instead of `git status`,
`git log` and `git diff --stat`: branch, ahead/behind, changed functions,
other agents' claims on them, open conflict packets and the last 5 commits,
in about 150 tokens. If a session-start hook already put that brief in your
context, you do not need to run it again.

Conflicts that Yonk still leaves in a file are real: two edits to the same
function. Resolve them by reading both sides, never by keeping both blindly.

**After a merge, and before you open a pull request**, run `yonk check`. It
looks at the merge in progress (else `HEAD`) and flags what a clean merge can
still break: a reference to a symbol the other side renamed or deleted, or a
definition both sides added. To check a branch against its target without
merging, run `yonk check --base origin/main --head HEAD` (it merges the
committed head onto the base in memory). Exit code 2 means a finding: fix it
before you push. The GitHub Action `kaiserarg/yonk/action` runs the same check
on every pull request and posts the findings as annotations.

**After you queue a pull request** with `yonk queue enqueue --pr N`, run
`yonk queue wait --pr N` (add `--remote origin` to both if the queue lives on
the remote). It ends when the PR has landed (exit 0) or left the queue without
landing (exit 1, with the reason). On exit 1, fix what it says, push, then
enqueue and wait again. `--timeout <secs>` exits 3 if the PR is still queued.

The same claim and who tools are exposed over MCP: run `yonk mcp` (stdio).

## Command reference

<!-- yonk:commands:begin -->
| Command | Use |
|---|---|
| `yonk setup` | Register yonk as a git merge driver (git config + .gitattributes). Flags: `--global`, `--uninstall`, `--dry-run`, `--jj`, `--no-merge-check`. |
| `yonk merge` | Git merge driver entry point: `yonk merge --marker-size %L %O %A %B %P`. Writes the result to OURS (or to `--output`); exits 1 when conflicts remain. Flags: `--marker-size`, `--conflict-style`, `--json`. |
| `yonk bench` | Replay a repo's past merges and report conflicts yonk would remove. Flags: `--limit`, `--since`, `--merges`, `--json`, `--why`, `--jobs`, `--markdown`, `--driver`, `--driver-timeout`. |
| `yonk claim` | Claim files or symbols you are about to edit so other agents avoid them. Flags: `--release`, `--ttl`, `--force`, `--intent`, `--agent`, `--json`, `--sync`, `--remote`, `--auto`, `--from-hook`. |
| `yonk who` | Show who else is touching a file or symbol. Flags: `--json`, `--intent`, `--agent`, `--sync`, `--remote`, `--from-hook`. |
| `yonk mcp` | Run the MCP server (tools: claim, who). Flags: `--repo`. |
| `yonk stats` | Show local merge totals, or a README badge (`--badge`). No telemetry. Flags: `--json`, `--card`, `--output`, `--period`. |
| `yonk doctor` | Check that yonk is set up to merge this repo's files (`--json` for machine output). |
| `yonk demo` | Watch 8 scripted agent branches merge with git, then with yonk (offline). Flags: `--speed`, `--no-color`. |
| `yonk radar` | Before editing: did another worktree or branch change this entity? Exits 2 if so. Flags: `--json`, `--agent`. |
| `yonk dupes` | Drift radar: functions duplicated across this worktree and other agents' worktrees and branches (`--check` exits 2). Flags: `--json`, `--threshold`, `--min-tokens`, `--no-branches`, `--no-cache`, `--all`, `--exclude`, `--no-default-excludes`, `--similar-to`, `--code`, `--lang`, `--base`, `--from-hook`. |
| `yonk blame` | The commits that changed one entity (`path::entity`), across renames; no diffs. Flags: `--limit`, `--json`. |
| `yonk log` | One line per commit: hash, agent or person, subject, Bead; `--entities` adds what changed; `-- path::entity` for one entity. Flags: `--max-count`, `--json`. |
| `yonk init` | Adopt yonk in one command: merge driver, plus agent hooks, skill and MCP server (`--agent`). Flags: `--harness`, `--dry-run`, `--undo`, `--keep-merge-driver`, `--no-merge-check`, `--orient-hook`, `--sync-claims`. |
| `yonk check` | After a merge, or on a PR with `--base`/`--head`: flag breaks across files (a rename here, a new caller of the old name there). Exits 2 if found. Flags: `--json`, `--strict`, `--format`, `--repo`, `--history`, `--fix`, `--onto`, `--from`. |
| `yonk explain` | Show which side won in each function of a merge commit (`--json`). Flags: `--install-hooks`. |
| `yonk outline` | List a file's entities (kind, name, line range) in a few tokens; members indented. Flags: `--rev`, `--json`. |
| `yonk preview` | Dry-run merging a branch in memory: per-file clean or conflict, and where git would conflict. Exits 1 on conflicts. Flags: `--into`, `--json`. |
| `yonk show` | Print one entity's source and line range: `yonk show <path>::<name>` (members as `Class.member`). Flags: `--rev`, `--json`, `--with-callers`. |
| `yonk edit` | Write code by entity: `yonk edit replace\|insert-after\|insert-before\|delete\|rename\|patch <path>::<name>`. Re-parses before writing; claims the entity. |
| `yonk context` | One entity's source, its callers (`path::entity  line: text`) and the tests that reach it, in a token budget. Flags: `--json`. |
| `yonk find` | Search entities by name across the repo: one `path::Entity  kind start-end` line each. Flags: `--json`, `--limit`. |
| `yonk verify` | List or run only the tests a diff against a base ref affects. Flags: `--base`, `--list`, `--why`, `--json`, `--history`, `--junit`, `--learn`, `--report`. |
| `yonk tests-for` | The tests that reach one entity (`path::entity`): ids, `--json`, or runnable `--cmd`. |
| `yonk daemon` | Keep the test map warm so `yonk verify --list` answers in milliseconds. Flags: `--stop`, `--status`, `--detach`, `--idle-timeout`. |
| `yonk status` | Changed entities in the worktree vs HEAD, one line per file (untracked and conflicted too). Flags: `--json`. |
| `yonk audit` | List and filter the audit log of agent merges (`--agent`, `--since`, `--path`), or `verify` its hash chain (exits 1 if tampered). Flags: `--until`, `--kind`, `--limit`, `--json`, `--log`. |
| `yonk policy` | Run the policy rules (`.yonk/policy.json` on the base) on a branch's changes: `yonk policy check --base <rev>`. Exits 1 on deny. |
| `yonk ci` | Run the .yonk/ci.toml pipeline on a change: claim, env, check, verify, policy, run. Flags: `--repo`. |
| `yonk queue` | Merge queue: batch non-overlapping PRs, test the merge, land it. Flags: `--repo`, `--remote`, `--main`. |
| `yonk sync` | Catch up with main: fetch, merge (or `--rebase`) with the yonk driver, re-run the semantic checks. Exits 1 on conflicts or breaks. Flags: `--remote`, `--onto`, `--save`, `--json`. |
| `yonk sync-pr` | For CI: merge the base into a PR branch with the yonk driver in a temp worktree, run `yonk check`, push only a clean merge (never forced). Exits 1 on conflicts (files listed) or breaks. Flags: `--base`, `--remote`, `--no-push`, `--json`. |
| `yonk land` | Ship the branch: sync, run the `[land] check`, push (never forced), open or update the PR via gh. `--dry-run` prints the plan. Flags: `--remote`, `--onto`, `--rebase`, `--save`, `--json`, `--no-pr`, `--bead`. |
| `yonk report` | Bundle the files of a bad merge (base, ours, theirs, results) into a redacted repro for an issue; no path: every conflicted file. Flags: `--merge`, `--out`, `--no-redact`, `--redact`. |
| `yonk refactor` | Rename a function or change its signature, rewriting every caller; records a `Yonk-Refactor:` trailer replayed at merge. Flags: `--add`, `--remove`, `--move`, `--op-json`, `--json`, `--commit`, `--message`. |
| `yonk capabilities` | For agents: every command's flags, exit codes, error codes and whether it changes files (`--json`). |
| `yonk lock` | After a lockfile conflict: `yonk lock fix` prints the command that regenerates each lockfile with its package manager. |
| `yonk completions` | Print a shell completion script: `yonk completions bash\|zsh\|fish\|powershell`. |
| `yonk why` | After a merge stops with conflicts: per conflicted file, why yonk left it (reason, entity or key) and the next step. Flags: `--json`. |
| `yonk conflicts` | After a conflicted merge: list the open conflict packets, or show one in full with `yonk conflicts <path>` (the conflicted functions, each block's ours/base/theirs and both sides' commit subjects). Flags: `--json`, `--max-bytes`. |
| `yonk resolve` | After a conflicted merge: fix one conflicted function (`<path>::<entity> --with <file\|->`, `--take ours\|theirs\|union`, or `--resolver <cmd>`), or several by short id (`<path> c1=ours c2=@fix.py`), re-check the file, stage it once clean. Exits 2 with reasons as JSON if refused. Flags: `--with`, `--take`, `--resolver`. |
| `yonk env` | Per-worktree services from docker-compose, on ports unique to the branch. |
| `yonk run` | Run a test command, print only the exit code, a summary and each failing test's first error lines: `yonk run -- cargo test`. Exits with the command's code. Flags: `--json`, `--lines`, `--tail`. |
| `yonk reuse` | For CI: skip a command when nothing it reads has changed since it last passed (watched with strace, any language): `yonk reuse -- npm test`; `--each 'tests/**/test_*.py' -- pytest {}` decides file by file. Exits with the command's code. Flags: `--each`, `--jobs`, `--scratch`, `--ignore`, `--env`, `--allow-network`, `--any-dir`, `--max-age`, `--recheck`, `--store`, `--stats`. |
| `yonk restack` | Rebase a stack of branches onto a moved base with the Yonk driver; never pushes. Flags: `--stack`, `--onto`, `--json`. |
| `yonk diff` | A diff by function: per file, the entities added, deleted, modified or renamed, with +/- lines; `--entity <path>::<name>` opens one. Flags: `--staged`, `--entity`, `--full`, `--json`. |
| `yonk plan` | Before work starts: predict which tasks in a list touch the same functions and suggest an order (`--json`). Flags: `--tasks`, `--repo`. |
| `yonk orient` | Start of a session: branch, ahead/behind, changed entities, untracked count, other agents' claims on those files, open conflict packets, last 5 commits; in about 150 tokens (`--json`). |
| `yonk save` | Commit with intent: stage tracked changes (or `--staged`), add `Yonk-Entities:`, `Yonk-Intent:` and `Bead:` (`--bead`) trailers. Exits 1 if nothing to save. Flags: `--intent`, `--json`. |
| `yonk undo` | Undo the last Yonk command that changed the repo (sync, land, save, resolve, setup): prints what changes, then restores HEAD, the branch, the index and the files; `N` goes N ops back, `--list` shows the log. Flags: `--json`. |
| `yonk headsup` | Heads-up notes between agents: `scan` queues a note for each agent whose code uses a function you changed; bare, prints and delivers yours (`--peek`, `--json`); `--impact <path>::<fn>` lists who uses it before you change it. Flags: `--impact`, `--agent`. |
<!-- yonk:commands:end -->
