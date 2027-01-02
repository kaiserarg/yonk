# Yonk CLI reference

<!-- Generated from `yonk --help` by crates/yonk/tests/cli_docs.rs. Do not edit by hand; regenerate with: UPDATE_CLI_DOCS=1 cargo test -p yonk --test cli_docs -->

This describes `main`, which can be ahead of the last release; `yonk --version` tells you yours.

Agent-native semantic merge: merges code function by function so parallel AI agents stop hitting false conflicts.

```text
Usage: yonk [OPTIONS] <COMMAND>

Commands:
  setup         Register yonk as a git merge driver (git config + .gitattributes)
  merge         Git merge driver entry point: `yonk merge --marker-size %L %O %A %B %P`. Writes the result to OURS (or to `--output`); exits 1 when conflicts remain
  bench         Replay a repo's past merges and report conflicts yonk would remove
  claim         Claim files or symbols you are about to edit so other agents avoid them
  who           Show who else is touching a file or symbol
  mcp           Run the MCP server (tools: claim, who)
  stats         Show local merge totals, or a README badge (`--badge`). No telemetry
  doctor        Check that yonk is set up to merge this repo's files (`--json` for machine output)
  demo          Watch 8 scripted agent branches merge with git, then with yonk (offline)
  radar         Before editing: did another worktree or branch change this entity? Exits 2 if so
  dupes         Drift radar: functions duplicated across this worktree and other agents' worktrees and branches (`--check` exits 2)
  blame         The commits that changed one entity (`path::entity`), across renames; no diffs
  log           One line per commit: hash, agent or person, subject, Bead; `--entities` adds what changed; `-- path::entity` for one entity
  init          Adopt yonk in one command: merge driver, plus agent hooks, skill and MCP server (`--agent`)
  check         After a merge, or on a PR with `--base`/`--head`: flag breaks across files (a rename here, a new caller of the old name there). Exits 2 if found
  explain       Show which side won in each function of a merge commit (`--json`)
  outline       List a file's entities (kind, name, line range) in a few tokens; members indented
  preview       Dry-run merging a branch in memory: per-file clean or conflict, and where git would conflict. Exits 1 on conflicts
  show          Print one entity's source and line range: `yonk show <path>::<name>` (members as `Class.member`)
  edit          Write code by entity: `yonk edit replace|insert-after|insert-before|delete|rename|patch <path>::<name>`. Re-parses before writing; claims the entity
  context       One entity's source, its callers (`path::entity  line: text`) and the tests that reach it, in a token budget
  find          Search entities by name across the repo: one `path::Entity  kind start-end` line each
  verify        List or run only the tests a diff against a base ref affects
  tests-for     The tests that reach one entity (`path::entity`): ids, `--json`, or runnable `--cmd`
  daemon        Keep the test map warm so `yonk verify --list` answers in milliseconds
  status        Changed entities in the worktree vs HEAD, one line per file (untracked and conflicted too)
  audit         List and filter the audit log of agent merges (`--agent`, `--since`, `--path`), or `verify` its hash chain (exits 1 if tampered)
  policy        Run the policy rules (`.yonk/policy.json` on the base) on a branch's changes: `yonk policy check --base <rev>`. Exits 1 on deny
  ci            Run the .yonk/ci.toml pipeline on a change: claim, env, check, verify, policy, run
  queue         Merge queue: batch non-overlapping PRs, test the merge, land it
  sync          Catch up with main: fetch, merge (or `--rebase`) with the yonk driver, re-run the semantic checks. Exits 1 on conflicts or breaks
  sync-pr       For CI: merge the base into a PR branch with the yonk driver in a temp worktree, run `yonk check`, push only a clean merge (never forced). Exits 1 on conflicts (files listed) or breaks
  land          Ship the branch: sync, run the `[land] check`, push (never forced), open or update the PR via gh. `--dry-run` prints the plan
  report        Bundle the files of a bad merge (base, ours, theirs, results) into a redacted repro for an issue; no path: every conflicted file
  refactor      Rename a function or change its signature, rewriting every caller; records a `Yonk-Refactor:` trailer replayed at merge
  capabilities  For agents: every command's flags, exit codes, error codes and whether it changes files (`--json`)
  lock          After a lockfile conflict: `yonk lock fix` prints the command that regenerates each lockfile with its package manager
  completions   Print a shell completion script: `yonk completions bash|zsh|fish|powershell`
  why           After a merge stops with conflicts: per conflicted file, why yonk left it (reason, entity or key) and the next step
  conflicts     After a conflicted merge: list the open conflict packets, or show one in full with `yonk conflicts <path>` (the conflicted functions, each block's ours/base/theirs and both sides' commit subjects)
  resolve       After a conflicted merge: fix one conflicted function (`<path>::<entity> --with <file|->`, `--take ours|theirs|union`, or `--resolver <cmd>`), or several by short id (`<path> c1=ours c2=@fix.py`), re-check the file, stage it once clean. Exits 2 with reasons as JSON if refused
  env           Per-worktree services from docker-compose, on ports unique to the branch
  run           Run a test command, print only the exit code, a summary and each failing test's first error lines: `yonk run -- cargo test`. Exits with the command's code
  restack       Rebase a stack of branches onto a moved base with the Yonk driver; never pushes
  diff          A diff by function: per file, the entities added, deleted, modified or renamed, with +/- lines; `--entity <path>::<name>` opens one
  plan          Before work starts: predict which tasks in a list touch the same functions and suggest an order (`--json`)
  orient        Start of a session: branch, ahead/behind, changed entities, untracked count, other agents' claims on those files, open conflict packets, last 5 commits; in about 150 tokens (`--json`)
  save          Commit with intent: stage tracked changes (or `--staged`), add `Yonk-Entities:`, `Yonk-Intent:` and `Bead:` (`--bead`) trailers. Exits 1 if nothing to save
  undo          Undo the last Yonk command that changed the repo (sync, land, save, resolve, setup): prints what changes, then restores HEAD, the branch, the index and the files; `N` goes N ops back, `--list` shows the log
  headsup       Heads-up notes between agents: `scan` queues a note for each agent whose code uses a function you changed; bare, prints and delivers yours (`--peek`, `--json`); `--impact <path>::<fn>` lists who uses it before you change it
  help          Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
  -V, --version                    Print version
```

## Commands

- [`yonk setup`](#yonk-setup): Register yonk as a git merge driver (git config + .gitattributes)
- [`yonk merge`](#yonk-merge): Git merge driver entry point: `yonk merge --marker-size %L %O %A %B %P`. Writes the result to OURS (or to `--output`); exits 1 when conflicts remain
- [`yonk bench`](#yonk-bench): Replay a repo's past merges and report conflicts yonk would remove
- [`yonk bench compare`](#yonk-bench-compare): Compare two benchmark runs; exits 1 on any regression (`bench/compare.rs`)
- [`yonk bench edit`](#yonk-bench-edit): Benchmark editing by entity name against search-and-replace (`bench/edit.rs`)
- [`yonk bench tokens`](#yonk-bench-tokens): Count an agent's tokens for status, log, diff, orient and a conflict, with git and with yonk (`bench/tokens.rs`)
- [`yonk claim`](#yonk-claim): Claim files or symbols you are about to edit so other agents avoid them
- [`yonk who`](#yonk-who): Show who else is touching a file or symbol
- [`yonk mcp`](#yonk-mcp): Run the MCP server (tools: claim, who)
- [`yonk stats`](#yonk-stats): Show local merge totals, or a README badge (`--badge`). No telemetry
- [`yonk doctor`](#yonk-doctor): Check that yonk is set up to merge this repo's files (`--json` for machine output)
- [`yonk demo`](#yonk-demo): Watch 8 scripted agent branches merge with git, then with yonk (offline)
- [`yonk radar`](#yonk-radar): Before editing: did another worktree or branch change this entity? Exits 2 if so
- [`yonk dupes`](#yonk-dupes): Drift radar: functions duplicated across this worktree and other agents' worktrees and branches (`--check` exits 2)
- [`yonk blame`](#yonk-blame): The commits that changed one entity (`path::entity`), across renames; no diffs
- [`yonk log`](#yonk-log): One line per commit: hash, agent or person, subject, Bead; `--entities` adds what changed; `-- path::entity` for one entity
- [`yonk init`](#yonk-init): Adopt yonk in one command: merge driver, plus agent hooks, skill and MCP server (`--agent`)
- [`yonk check`](#yonk-check): After a merge, or on a PR with `--base`/`--head`: flag breaks across files (a rename here, a new caller of the old name there). Exits 2 if found
- [`yonk explain`](#yonk-explain): Show which side won in each function of a merge commit (`--json`)
- [`yonk outline`](#yonk-outline): List a file's entities (kind, name, line range) in a few tokens; members indented
- [`yonk preview`](#yonk-preview): Dry-run merging a branch in memory: per-file clean or conflict, and where git would conflict. Exits 1 on conflicts
- [`yonk show`](#yonk-show): Print one entity's source and line range: `yonk show <path>::<name>` (members as `Class.member`)
- [`yonk edit`](#yonk-edit): Write code by entity: `yonk edit replace|insert-after|insert-before|delete|rename|patch <path>::<name>`. Re-parses before writing; claims the entity
- [`yonk edit replace`](#yonk-edit-replace): Replace an entity with new code (what `yonk show` prints, changed)
- [`yonk edit insert-after`](#yonk-edit-insert-after): Insert new code after an entity, at its indentation
- [`yonk edit insert-before`](#yonk-edit-insert-before): Insert new code before an entity (and its doc comment), at its indentation
- [`yonk edit delete`](#yonk-edit-delete): Delete an entity with its doc comment, decorators and one blank gap
- [`yonk edit rename`](#yonk-edit-rename): Rename an entity's identifier: in its own text, or `--file-wide` in the whole file (never in comments or strings)
- [`yonk edit patch`](#yonk-edit-patch): Replace a snippet inside one entity: `--old` must be unique there; tab/space and indent drift are tolerated
- [`yonk context`](#yonk-context): One entity's source, its callers (`path::entity  line: text`) and the tests that reach it, in a token budget
- [`yonk find`](#yonk-find): Search entities by name across the repo: one `path::Entity  kind start-end` line each
- [`yonk verify`](#yonk-verify): List or run only the tests a diff against a base ref affects
- [`yonk tests-for`](#yonk-tests-for): The tests that reach one entity (`path::entity`): ids, `--json`, or runnable `--cmd`
- [`yonk daemon`](#yonk-daemon): Keep the test map warm so `yonk verify --list` answers in milliseconds
- [`yonk status`](#yonk-status): Changed entities in the worktree vs HEAD, one line per file (untracked and conflicted too)
- [`yonk audit`](#yonk-audit): List and filter the audit log of agent merges (`--agent`, `--since`, `--path`), or `verify` its hash chain (exits 1 if tampered)
- [`yonk audit verify`](#yonk-audit-verify): Check the hash chain end to end, and the head anchored in the git ref refs/yonk/audit-head (catches a full rewrite); exits 1 and names the first bad record if it is broken
- [`yonk policy`](#yonk-policy): Run the policy rules (`.yonk/policy.json` on the base) on a branch's changes: `yonk policy check --base <rev>`. Exits 1 on deny
- [`yonk policy check`](#yonk-policy-check): Evaluate the policy on the changes `--head` made since it forked from `--base`. Exits 1 on deny
- [`yonk ci`](#yonk-ci): Run the .yonk/ci.toml pipeline on a change: claim, env, check, verify, policy, run
- [`yonk ci init`](#yonk-ci-init): Write a starting pipeline to .yonk/ci.toml
- [`yonk ci plan`](#yonk-ci-plan): Print the pipeline of .yonk/ci.toml
- [`yonk ci run`](#yonk-ci-run): Run the pipeline on the change `--head` made since it forked from main. Exits 1 when a required step fails, and 0 without landing the change when the queue is paused
- [`yonk ci savings`](#yonk-ci-savings): From GitHub's run history: which workflows cost a lot and catch almost nothing by themselves, what running them less often saves, and how many runs and minutes each landed pull request took. Changes nothing; needs `gh`
- [`yonk queue`](#yonk-queue): Merge queue: batch non-overlapping PRs, test the merge, land it
- [`yonk queue init`](#yonk-queue-init): Write the GitHub workflow that runs the queue, .github/workflows/yonk-queue.yml. The main branch, the toolchains and the test command come from this repository; without tests to run it stops
- [`yonk queue enqueue`](#yonk-queue-enqueue): Add a PR to the queue (again, after a new push: it goes to the back)
- [`yonk queue dequeue`](#yonk-queue-dequeue): Take a PR out of the queue
- [`yonk queue pause`](#yonk-queue-pause): Stop landing, such as for a release or an incident. PRs can still join and leave the queue and keep their order, but `run` starts no batch and lands nothing until `yonk queue resume`, on every machine. A batch that is being tested may finish its test; if it passes, it is tested again after the resume
- [`yonk queue resume`](#yonk-queue-resume): Let a paused queue land again. Start `yonk queue run` then: this doesn't
- [`yonk queue status`](#yonk-queue-status): Show the queue, the next batch and recent events
- [`yonk queue stats`](#yonk-queue-stats): Show what the queue did over a period: the PRs that landed and in how many batches, those sent back and why, retries, how long main was held as broken, and the time from queued to landed
- [`yonk queue recheck`](#yonk-queue-recheck): Merge past landings of main again with this yonk and list those that come out differently. Changes no ref, worktree or index. Exit 1 if one differs
- [`yonk queue wait`](#yonk-queue-wait): Wait until a PR has landed, or print why it was ejected. Exits 0 when it landed, 1 when it left the queue without landing, 2 on an error (such as a PR that was never queued) and 3 on `--timeout`
- [`yonk queue run`](#yonk-queue-run): Build, test and land batches until the queue is empty. Exits 0 when done or when the queue is paused, 2 on an error, 3 when PRs are held because main fails its own tests and 4 when the tests could not run (see `--test-cmd`)
- [`yonk sync`](#yonk-sync): Catch up with main: fetch, merge (or `--rebase`) with the yonk driver, re-run the semantic checks. Exits 1 on conflicts or breaks
- [`yonk sync-pr`](#yonk-sync-pr): For CI: merge the base into a PR branch with the yonk driver in a temp worktree, run `yonk check`, push only a clean merge (never forced). Exits 1 on conflicts (files listed) or breaks
- [`yonk land`](#yonk-land): Ship the branch: sync, run the `[land] check`, push (never forced), open or update the PR via gh. `--dry-run` prints the plan
- [`yonk report`](#yonk-report): Bundle the files of a bad merge (base, ours, theirs, results) into a redacted repro for an issue; no path: every conflicted file
- [`yonk refactor`](#yonk-refactor): Rename a function or change its signature, rewriting every caller; records a `Yonk-Refactor:` trailer replayed at merge
- [`yonk capabilities`](#yonk-capabilities): For agents: every command's flags, exit codes, error codes and whether it changes files (`--json`)
- [`yonk lock`](#yonk-lock): After a lockfile conflict: `yonk lock fix` prints the command that regenerates each lockfile with its package manager
- [`yonk lock fix`](#yonk-lock-fix): Print the command that regenerates each lockfile (`<path>  <command>`); runs nothing. Exits 1 if none found
- [`yonk completions`](#yonk-completions): Print a shell completion script: `yonk completions bash|zsh|fish|powershell`
- [`yonk why`](#yonk-why): After a merge stops with conflicts: per conflicted file, why yonk left it (reason, entity or key) and the next step
- [`yonk conflicts`](#yonk-conflicts): After a conflicted merge: list the open conflict packets, or show one in full with `yonk conflicts <path>` (the conflicted functions, each block's ours/base/theirs and both sides' commit subjects)
- [`yonk resolve`](#yonk-resolve): After a conflicted merge: fix one conflicted function (`<path>::<entity> --with <file|->`, `--take ours|theirs|union`, or `--resolver <cmd>`), or several by short id (`<path> c1=ours c2=@fix.py`), re-check the file, stage it once clean. Exits 2 with reasons as JSON if refused
- [`yonk env`](#yonk-env): Per-worktree services from docker-compose, on ports unique to the branch
- [`yonk env hook`](#yonk-env-hook): Reconcile linked worktrees after a Git event (best effort)
- [`yonk env hooks`](#yonk-env-hooks): Manage automatic worktree environment hooks
- [`yonk env hooks install`](#yonk-env-hooks-install): Install automatic environment reconciliation
- [`yonk env hooks uninstall`](#yonk-env-hooks-uninstall): Remove Yonk environment hook blocks
- [`yonk env up`](#yonk-env-up): Start this worktree's compose services on ports unique to its branch
- [`yonk env down`](#yonk-env-down): Stop this worktree's compose services
- [`yonk env router`](#yonk-env-router): Serve each branch's app at http://<branch>.localhost:<port>/
- [`yonk run`](#yonk-run): Run a test command, print only the exit code, a summary and each failing test's first error lines: `yonk run -- cargo test`. Exits with the command's code
- [`yonk restack`](#yonk-restack): Rebase a stack of branches onto a moved base with the Yonk driver; never pushes
- [`yonk diff`](#yonk-diff): A diff by function: per file, the entities added, deleted, modified or renamed, with +/- lines; `--entity <path>::<name>` opens one
- [`yonk plan`](#yonk-plan): Before work starts: predict which tasks in a list touch the same functions and suggest an order (`--json`)
- [`yonk orient`](#yonk-orient): Start of a session: branch, ahead/behind, changed entities, untracked count, other agents' claims on those files, open conflict packets, last 5 commits; in about 150 tokens (`--json`)
- [`yonk save`](#yonk-save): Commit with intent: stage tracked changes (or `--staged`), add `Yonk-Entities:`, `Yonk-Intent:` and `Bead:` (`--bead`) trailers. Exits 1 if nothing to save
- [`yonk undo`](#yonk-undo): Undo the last Yonk command that changed the repo (sync, land, save, resolve, setup): prints what changes, then restores HEAD, the branch, the index and the files; `N` goes N ops back, `--list` shows the log
- [`yonk headsup`](#yonk-headsup): Heads-up notes between agents: `scan` queues a note for each agent whose code uses a function you changed; bare, prints and delivers yours (`--peek`, `--json`); `--impact <path>::<fn>` lists who uses it before you change it
- [`yonk headsup scan`](#yonk-headsup-scan): Find the other worktrees and branches whose code uses a function this worktree changed the contract of, and queue a note for each of their agents; prints how many notes went to which agent

## `yonk setup`

Register yonk as a git merge driver (git config + .gitattributes)

```text
Usage: yonk setup [OPTIONS]

Options:
      --global                     Write the user's git config and global attributes file instead of this repo's
      --uninstall                  Remove yonk's git config and `.gitattributes` block
      --dry-run                    Print the changes without writing anything
      --jj                         Write yonk's merge tool into jj's repo config (user config with --global) instead
      --no-merge-check             Do not install the git hooks that run `yonk check` on every merge before it is committed (pre-merge-commit, pre-commit, post-merge, post-commit, post-rewrite)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk setup
```

## `yonk merge`

Git merge driver entry point: `yonk merge --marker-size %L %O %A %B %P`. Writes the result to OURS (or to `--output`); exits 1 when conflicts remain

```text
Usage: yonk merge [OPTIONS] <BASE> <OURS> <THEIRS> [PATH]

Arguments:
  <BASE>
  <OURS>
  <THEIRS>
  [PATH]    Path of the file in the repo (git's %P), used for language detection

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
  -o, --output <OUTPUT>            Write the merge result here instead of overwriting OURS (for jj's `$output`)
      --marker-size <N>            Length of the conflict markers (git's %L); 0 or an invalid value means 7
      --conflict-style <STYLE>     Conflict style: merge, diff3 or zdiff3. Default: git's `merge.conflictStyle`, or diff3 with `--output` (jj, whose marker parser needs the `|||||||` base section)
      --json                       Print a `yonk/merge` JSON report on stdout (see docs/EMBEDDING.md)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk merge --marker-size 7 base.ts ours.ts theirs.ts src/app.ts
```

## `yonk bench`

Replay a repo's past merges and report conflicts yonk would remove

```text
Usage: yonk bench [OPTIONS]
       yonk bench <COMMAND>

Commands:
  compare  Compare two benchmark runs; exits 1 on any regression (`bench/compare.rs`)
  edit     Benchmark editing by entity name against search-and-replace (`bench/edit.rs`)
  tokens   Count an agent's tokens for status, log, diff, orient and a conflict, with git and with yonk (`bench/tokens.rs`)
  help     Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --limit <N>                  Replay at most this many merge commits (newest first)
      --since <DATE>               Only replay merges newer than this date (anything `git log --since` accepts)
      --merges <FILE>              Replay the merges listed in FILE, in file order, instead of HEAD's history: one per line, `<merge>` or `<merge> <ours> <theirs>` (`bench/merge_list.rs`)
      --json                       Print one JSON document on stdout instead of the report (fields: `bench/report.rs`)
      --why                        Give every file Yonk leaves conflicted a reason (`bench/why.rs`)
      --jobs <N>                   Replay this many merges at once (default: the number of CPUs)
      --markdown <RUN.json>        Print the docs/BENCHMARK.md table for a benchmark run's JSON instead of replaying (`bench/markdown.rs`)
      --driver <CMD>               Merge with this external git merge-driver command instead of Yonk's engine (`%O %A %B %P %L` as in git), scored the same way (`bench/external.rs`)
      --driver-timeout <SECS>      Per-file timeout for `--driver`, in seconds; a driver that runs longer is a driver error [default: 30]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk bench --limit 200
```

## `yonk bench compare`

Compare two benchmark runs; exits 1 on any regression (`bench/compare.rs`)

```text
Usage: yonk bench compare [OPTIONS] <OLD.json> <NEW.json>

Arguments:
  <OLD.json>  The earlier run (e.g. the last public `bench/latest.json`)
  <NEW.json>  The run to check against it

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print one JSON document on stdout instead of the table
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk bench compare old.json new.json
```

## `yonk bench edit`

Benchmark editing by entity name against search-and-replace (`bench/edit.rs`)

```text
Usage: yonk bench edit [OPTIONS] [PATH]...

Arguments:
  [PATH]...  Files or directories to benchmark (default: the current directory)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --limit <N>                  Benchmark at most this many functions and methods per file
      --json                       Print one JSON document on stdout instead of the table
      --markdown                   Print a short markdown table instead of the text table
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk bench edit --help
```

## `yonk bench tokens`

Count an agent's tokens for status, log, diff, orient and a conflict, with git and with yonk (`bench/tokens.rs`)

```text
Usage: yonk bench tokens [OPTIONS] [REPO]...

Arguments:
  [REPO]...  Repositories to measure (default: the current directory)

Options:
      --commit <REV>               Look for the recent commit from this revision (default `HEAD`)
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print one `yonk/bench-tokens` JSON document
      --markdown <RUN.json>        Render docs/AGENT_TOKENS.md from a `--json` document instead of running
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk bench tokens --help
```

## `yonk claim`

Claim files or symbols you are about to edit so other agents avoid them

```text
Usage: yonk claim [OPTIONS] [TARGETS]...

Arguments:
  [TARGETS]...  `<path>` or `<path>::<symbol>` targets to claim. With `--release` and no targets, releases all of this agent's claims

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --release                    Release the targets instead of claiming them
      --ttl <TTL>                  How long the claim lives, e.g. 30m, 2h, 1d [default: 2h]
      --force                      Claim even when another agent holds an overlapping claim
      --intent <INTENT>            What you plan to do: replace (rewrite), extend (only add), remove (delete) or read. extend+extend and anything+read don't clash; replace or remove clash with every other writer [default: replace] [possible values: replace, extend, remove, read]
      --agent <AGENT>              Agent id (default: $YONK_AGENT_ID, else $YONK_AGENT, else the worktree path and this clone's id)
      --json                       Print a `yonk/claim` JSON report instead of text (exit codes unchanged)
      --sync                       Share claims across machines: sync with the remote's refs/yonk/claims first (falls back to local claims with a warning when offline)
      --remote <NAME>              Remote to sync claims with (default: origin). Implies --sync
      --auto                       Claim the entities changed since HEAD in the given files (default: all changed files), refreshing this agent's own claims
      --from-hook                  With --auto: take the file from a post-edit hook payload (JSON) on stdin; prints nothing and always exits 0
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk claim src/auth.ts::login --ttl 30m
```

## `yonk who`

Show who else is touching a file or symbol

```text
Usage: yonk who [OPTIONS] [TARGET]

Arguments:
  [TARGET]  Optional `<path>` or `<path>::<symbol>` to filter by

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print a `yonk/who` JSON document (see docs/EMBEDDING.md)
      --intent <INTENT>            Only list other agents' claims that clash with a plan to do this to the target (replace, extend, remove or read). Exits 4 if any clash [possible values: replace, extend, remove, read]
      --agent <AGENT>              Agent id whose own claims `--intent` ignores (default: $YONK_AGENT, else the worktree path and this clone's id)
      --sync                       Share claims across machines: sync with the remote's refs/yonk/claims first (falls back to local claims with a warning when offline)
      --remote <NAME>              Remote to sync claims with (default: origin). Implies --sync
      --from-hook                  Read a Claude Code PreToolUse hook payload (JSON) on stdin and report other agents' live claims on the file about to be edited, as hook output for Claude. Prints nothing when there are none; always exits 0
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk who src/auth.ts
```

## `yonk mcp`

Run the MCP server (tools: claim, who)

```text
Usage: yonk mcp [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --repo <DIR>                 Repository (or any directory inside it) whose claim board to serve. Default: the working directory. Use it when the MCP client starts the server outside the workspace, e.g. from a global config
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk mcp --repo .
```

## `yonk stats`

Show local merge totals, or a README badge (`--badge`). No telemetry

```text
Usage: yonk stats [OPTIONS]

Options:
      --badge                      Print a shields.io badge (markdown) showing conflicts avoided
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print a `yonk/stats` JSON document (see docs/EMBEDDING.md)
      --card                       Print a shareable SVG card (1200x630) of what yonk saved. Built from local stats only; nothing is uploaded
  -o, --output <FILE>              Write the card to this file instead of stdout
      --period <PERIOD>            Time window: week, month or all. Default: week for --card, all otherwise
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk stats --badge
```

## `yonk doctor`

Check that yonk is set up to merge this repo's files (`--json` for machine output)

```text
Usage: yonk doctor [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the `yonk/doctor` JSON document (a `checks` array of {check, status, detail, fix}) instead of text
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk doctor --help
```

## `yonk demo`

Watch 8 scripted agent branches merge with git, then with yonk (offline)

```text
Usage: yonk demo [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --speed <SPEED>              Playback speed: 2 is twice as fast, 0.5 half as fast. Only the pauses change; the merges are real either way [default: 1]
      --no-color                   Plain output without colors (also when NO_COLOR is set, stdout is not a terminal, or in agent output mode)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk demo --speed 2
```

## `yonk radar`

Before editing: did another worktree or branch change this entity? Exits 2 if so

```text
Usage: yonk radar [OPTIONS] <TARGET>

Arguments:
  <TARGET>  `<path>` or `<path>::<symbol>` you are about to edit

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the report as JSON
      --agent <AGENT>              Agent id whose own claims are ignored (default: $YONK_AGENT_ID, else $YONK_AGENT, else the worktree path and this clone's id)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk radar src/auth.ts::login
```

## `yonk dupes`

Drift radar: functions duplicated across this worktree and other agents' worktrees and branches (`--check` exits 2)

```text
Usage: yonk dupes [OPTIONS] [PATHS]...

Arguments:
  [PATHS]...  Only report groups with a function in these files or directories

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the report as JSON
      --threshold <THRESHOLD>      Similarity (0..1) at or above which functions are duplicates [default: 0.8]
      --min-tokens <MIN_TOKENS>    Ignore functions with fewer normalised tokens [default: 40]
      --no-branches                Scan only this worktree, not other worktrees and local branches
      --no-cache                   Do not read or write the fingerprint cache
      --all                        Also report duplicates entirely within this worktree
      --exclude <PATTERN>          Also skip paths matching this gitignore-style pattern (repeatable; added to `.yonkignore` and the built-in fixture/vendor excludes)
      --no-default-excludes        Do not skip test fixtures and vendored code by default (`fixtures/`, `testdata/`, `vendor/`, `third_party/`, `node_modules/`, `*.min.js`)
      --similar-to <PATH::NAME>    List functions similar to this one: `<path>::<name>`
      --code <FILE|->              List functions similar to each function of this source (`-` = stdin)
      --lang <LANG>                Language of `--code`: a name (`python`), extension (`ts`) or path
      --check                      Exit 2 when a function here duplicates one in another worktree or branch (with --similar-to/--code: when anything matches)
      --base <REF>                 With --check: the main line to take the merge base with, for repos whose main line is not origin/main, main or master
      --from-hook                  Read a pre-edit hook payload (JSON) on stdin and warn when the edit adds a function similar to one that already exists. Prints hook JSON or nothing; always exits 0
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk dupes --help
```

## `yonk blame`

The commits that changed one entity (`path::entity`), across renames; no diffs

```text
Usage: yonk blame [OPTIONS] <TARGET>

Arguments:
  <TARGET>  `<path>::<entity>`, e.g. `src/a.ts::foo` or `app.py::Cart.total`

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --limit <LIMIT>              Show at most this many commits [default: 5]
      --json                       Print the result as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk blame src/auth.ts::login --limit 10
```

## `yonk log`

One line per commit: hash, agent or person, subject, Bead; `--entities` adds what changed; `-- path::entity` for one entity

```text
Usage: yonk log [OPTIONS] [RANGE] [-- <PATH|PATH::ENTITY>...]

Arguments:
  [RANGE]                 Revision or range, as `git log` takes it (default `HEAD`), e.g. `main..feature`
  [PATH|PATH::ENTITY]...  After `--`: limit to these paths, or give one `path::entity` for the history of that entity (follows renames)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
  -n, --max-count <N>              Show at most this many commits [default: 20]
      --entities                   List the entities each commit changed, per file (`~` modified, `+` added, `-` deleted, `old->new` renamed); a merge against its first parent
      --json                       Print the result as JSON (`yonk/log`)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk log -n 10 --entities -- src/auth.ts::login
```

## `yonk init`

Adopt yonk in one command: merge driver, plus agent hooks, skill and MCP server (`--agent`)

```text
Usage: yonk init [OPTIONS]

Options:
      --agent                      Also detect coding-agent harnesses (Claude Code, Codex, Cursor, OpenCode, Grok Build, Gemini CLI) and install Yonk's hook, skill, instructions and MCP server for each
      --harness <NAME>             Set up these harnesses instead of the detected ones (repeatable; implies --agent) [possible values: claude-code, codex, cursor, opencode, grok-build, gemini-cli]
      --dry-run                    Print the receipt of what would change without writing anything
      --undo                       Remove what `yonk init` installs (with --agent and no --harness: for every harness)
      --keep-merge-driver          With --undo, leave the merge driver in place. The install receipt's undo command adds this when the driver was there before `yonk init` (for example from `yonk setup`)
      --no-merge-check             Do not install the git hooks that run `yonk check` on every merge before it is committed
      --orient-hook                Also install the session-start hook that runs `yonk orient` (Claude Code, Codex, Cursor and Gemini CLI), so each session opens with a short brief of where the worktree stands (implies --agent). Opt-in because it adds context to every session; --undo removes it either way
      --sync-claims                Make the auto-claim hook share its claims with other machines: after an edit it pushes them to `origin` (refs/yonk/claims), at most about once a minute for the same code. Claude Code only; implies --agent. Opt-in because it writes to the remote and adds network time to edits; --undo removes the hook either way
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk init --agent
```

## `yonk check`

After a merge, or on a PR with `--base`/`--head`: flag breaks across files (a rename here, a new caller of the old name there). Exits 2 if found

```text
Usage: yonk check [OPTIONS] [REV]

Arguments:
  [REV]
          Merge commit to check. Default: the merge in progress, else `HEAD`

Options:
      --dry-run
          Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`

      --json
          Print the report as JSON

      --strict
          Exit 2 on any finding, including functions both sides edited, and in PR mode on a conflict in a file that git merges cleanly

      --base <BASE>
          PR mode: the branch the PR merges into (its target), e.g. `origin/main`. Merges `--head` onto it in memory and checks the result

      --head <HEAD>
          PR mode: the PR's head commit or branch

      --format <FORMAT>
          PR mode output format (`--json` is the same as `--format json`)

          Possible values:
          - text:   One line per finding
          - github: GitHub Actions workflow commands (`::warning file=...::...`)
          - json:   A JSON object with `findings`, `conflicts`, `files` and `clear`

  -C, --repo <REPO>
          PR mode: the repository to check (default: the current directory)

      --history <N>
          Replay the last N merged changes of `HEAD` and list the ones with a break, and how many were checked, skipped or failed to run. A squashed change needs its pull request's head (`refs/pull/N/head`) in the clone

      --fix
          Rewrite the working tree's broken callers with the refactors the other side recorded (`Yonk-Refactor:` trailers), then check again. For a merge (in progress or at HEAD), a rebase or cherry-pick (`--onto`), or a forge merge pulled in. A file whose rewrite is refused is left as is

      --onto <REV>
          Check HEAD as a rebase (or cherry-pick) onto this commit: ours is where HEAD forked from it, theirs `--from`. Default with `--fix` when HEAD is not a merge: `@{upstream}`

      --from <REV>
          With `--onto`: the branch tip before the rebase [default: ORIG_HEAD]

      --output-mode <OUTPUT_MODE>
          Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output

          [default: auto]
          [possible values: auto, human, agent]

      --budget <TOKENS>
          Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest

      --cursor <CURSOR>
          Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments

  -h, --help
          Print help (see a summary with '-h')
```

Example:

```bash
yonk check --base origin/main --head HEAD --format github
```

## `yonk explain`

Show which side won in each function of a merge commit (`--json`)

```text
Usage: yonk explain [OPTIONS] [COMMIT]

Arguments:
  [COMMIT]  The merge commit to explain (default: HEAD)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the note as JSON
      --install-hooks              Install the post-merge and post-commit hooks that write the notes, and turn on provenance recording in this repo
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk explain --help
```

## `yonk outline`

List a file's entities (kind, name, line range) in a few tokens; members indented

```text
Usage: yonk outline [OPTIONS] <PATHS>...

Arguments:
  <PATHS>...  Files to outline

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --rev <REV>                  Read the files at this git revision instead of the working tree
      --json                       Print the outline as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk outline src/auth.ts
```

## `yonk preview`

Dry-run merging a branch in memory: per-file clean or conflict, and where git would conflict. Exits 1 on conflicts

```text
Usage: yonk preview [OPTIONS] <REV>

Arguments:
  <REV>  The branch or commit to merge

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --into <REV>                 The branch or commit to merge into (default: `HEAD`) [default: HEAD]
      --json                       Print the report as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk preview feature-branch --into main
```

## `yonk show`

Print one entity's source and line range: `yonk show <path>::<name>` (members as `Class.member`)

```text
Usage: yonk show [OPTIONS] <TARGET>

Arguments:
  <TARGET>  `<path>::<name>`, `<path>::<Class>.<member>` (or `<member>` alone when unique)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --rev <REV>                  Read the file at this git revision instead of the working tree
      --json                       Print the entity as JSON
      --with-callers               Also list the entities in the same file that call this one
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk show src/auth.ts::login --with-callers
```

## `yonk edit`

Write code by entity: `yonk edit replace|insert-after|insert-before|delete|rename|patch <path>::<name>`. Re-parses before writing; claims the entity

```text
Usage: yonk edit [OPTIONS] <COMMAND>

Commands:
  replace        Replace an entity with new code (what `yonk show` prints, changed)
  insert-after   Insert new code after an entity, at its indentation
  insert-before  Insert new code before an entity (and its doc comment), at its indentation
  delete         Delete an entity with its doc comment, decorators and one blank gap
  rename         Rename an entity's identifier: in its own text, or `--file-wide` in the whole file (never in comments or strings)
  patch          Replace a snippet inside one entity: `--old` must be unique there; tab/space and indent drift are tolerated
  help           Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk edit --help
```

## `yonk edit replace`

Replace an entity with new code (what `yonk show` prints, changed)

```text
Usage: yonk edit replace [OPTIONS] <TARGET>

Arguments:
  <TARGET>  `<path>::<name>` or `<path>::<Class>.<member>`

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the result as JSON
      --no-claim                   Don't claim the entity on the claim board
      --force                      Edit even if another agent holds a clashing claim on the entity
      --agent <AGENT>              Claim as this agent (default: $YONK_AGENT_ID, $YONK_AGENT, the worktree)
      --from <FILE>                Read the new code from this file (default: stdin)
      --text <TEXT>                The new code, inline
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk edit replace --help
```

## `yonk edit insert-after`

Insert new code after an entity, at its indentation

```text
Usage: yonk edit insert-after [OPTIONS] <TARGET>

Arguments:
  <TARGET>  `<path>::<name>` or `<path>::<Class>.<member>`

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the result as JSON
      --no-claim                   Don't claim the entity on the claim board
      --force                      Edit even if another agent holds a clashing claim on the entity
      --agent <AGENT>              Claim as this agent (default: $YONK_AGENT_ID, $YONK_AGENT, the worktree)
      --from <FILE>                Read the new code from this file (default: stdin)
      --text <TEXT>                The new code, inline
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk edit insert-after --help
```

## `yonk edit insert-before`

Insert new code before an entity (and its doc comment), at its indentation

```text
Usage: yonk edit insert-before [OPTIONS] <TARGET>

Arguments:
  <TARGET>  `<path>::<name>` or `<path>::<Class>.<member>`

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the result as JSON
      --no-claim                   Don't claim the entity on the claim board
      --force                      Edit even if another agent holds a clashing claim on the entity
      --agent <AGENT>              Claim as this agent (default: $YONK_AGENT_ID, $YONK_AGENT, the worktree)
      --from <FILE>                Read the new code from this file (default: stdin)
      --text <TEXT>                The new code, inline
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk edit insert-before --help
```

## `yonk edit delete`

Delete an entity with its doc comment, decorators and one blank gap

```text
Usage: yonk edit delete [OPTIONS] <TARGET>

Arguments:
  <TARGET>  `<path>::<name>` or `<path>::<Class>.<member>`

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the result as JSON
      --no-claim                   Don't claim the entity on the claim board
      --force                      Edit even if another agent holds a clashing claim on the entity
      --agent <AGENT>              Claim as this agent (default: $YONK_AGENT_ID, $YONK_AGENT, the worktree)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk edit delete --help
```

## `yonk edit rename`

Rename an entity's identifier: in its own text, or `--file-wide` in the whole file (never in comments or strings)

```text
Usage: yonk edit rename [OPTIONS] <TARGET> <NEW_NAME>

Arguments:
  <TARGET>    `<path>::<name>` or `<path>::<Class>.<member>`
  <NEW_NAME>  The new identifier

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the result as JSON
      --no-claim                   Don't claim the entity on the claim board
      --force                      Edit even if another agent holds a clashing claim on the entity
      --agent <AGENT>              Claim as this agent (default: $YONK_AGENT_ID, $YONK_AGENT, the worktree)
      --file-wide                  Rename every use in the file, not only inside the entity
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk edit rename --help
```

## `yonk edit patch`

Replace a snippet inside one entity: `--old` must be unique there; tab/space and indent drift are tolerated

```text
Usage: yonk edit patch [OPTIONS] --old <OLD> --new <NEW> <TARGET>

Arguments:
  <TARGET>  `<path>::<name>` or `<path>::<Class>.<member>`

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the result as JSON
      --no-claim                   Don't claim the entity on the claim board
      --force                      Edit even if another agent holds a clashing claim on the entity
      --agent <AGENT>              Claim as this agent (default: $YONK_AGENT_ID, $YONK_AGENT, the worktree)
      --old <OLD>                  The text to replace: unique inside the entity, indentation may differ (whole lines match before part of a line)
      --new <NEW>                  The replacement, in the same indentation as `--old` (empty deletes)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk edit patch --help
```

## `yonk context`

One entity's source, its callers (`path::entity  line: text`) and the tests that reach it, in a token budget

```text
Usage: yonk context [OPTIONS] <TARGET>

Arguments:
  <TARGET>  `<path>::<name>` or `<path>::<Class>.<member>`, as for `yonk show`

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the context as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk context --help
```

## `yonk find`

Search entities by name across the repo: one `path::Entity  kind start-end` line each

```text
Usage: yonk find [OPTIONS] <PATTERN> [PATHS]...

Arguments:
  <PATTERN>   Name to search for: a substring (`inc`), or a glob (`Counter.*`, `get_*`); with `::`, matched against `path::name` (`src/*::*`)
  [PATHS]...  Only search these files or directories (default: the current directory)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the matches as JSON
      --limit <LIMIT>              Print at most this many matches, then a `+N more` line (0: no limit) [default: 50]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk find 'get_*' src --limit 20
```

## `yonk verify`

List or run only the tests a diff against a base ref affects

```text
Usage: yonk verify [OPTIONS]

Options:
      --base <BASE>                Compare against the merge base of this ref and HEAD [default: origin/main, else main, else master]
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --list                       Print the affected test ids, one per line, instead of running them (with Vitest, Jest, Bun, pytest, go test, cargo test or JUnit)
      --why <TEST>                 Show the shortest dependency chain from each reaching change to a repo-relative test path or --list id. Runs nothing
      --json                       Print the selection as one JSON object (for harnesses), with known flaky tests under `flaky` (still selected). Runs nothing
      --history <N>                Replay the last N first-parent commits of HEAD instead: for each, how many tests verify would have selected with its first parent as the base, then the median and mean share and the top reasons for full runs. Runs no test (see --run-skipped) and sends nothing anywhere. Prints Markdown, or one object with --json. Commits are checked out in a temporary worktree; yours is not touched
      --junit <FILE>               With --history: a JUnit XML report of a full run, to add the seconds of tests each commit would have skipped (repeatable). A test file without a duration is counted as unknown, not as zero
      --run-skipped                With --history: also run the tests each commit would have skipped, and report any that fails there but not on the parent commit. Slow: every commit starts from a clean checkout, without installed dependencies. Exits 1 if a failure was missed, or a commit or test could not run (the root commit skips nothing)
      --learn                      For CI: run every test, and report what the selection would have skipped and any failure it would have missed. Selected and other tests run apart where possible, and the whole suite runs too if a part fails: that decides the exit status. A failure that needs both parts to run together is not seen if each passes alone. Prints Markdown, and appends it to $GITHUB_STEP_SUMMARY when that is set
      --report <FILE>              With --learn: also write the report to this file as JSON (no source code, runner output or environment). Keep it out of the repository or ignored by git, or the next run sees it as a change
      --only <FILE>                Run exactly the tests listed in this file, one per line, and select nothing: a test file, a pytest node id, a Go `./pkg` or `./pkg#TestA`, or `cargo <target> <name>`. Tests whose file is not here are left out. Exits 1 if a test failed, 2 if they could not be run
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk verify --base origin/main --list
```

## `yonk tests-for`

The tests that reach one entity (`path::entity`): ids, `--json`, or runnable `--cmd`

```text
Usage: yonk tests-for [OPTIONS] <TARGET>

Arguments:
  <TARGET>  `<path>::<entity>` (members as `Class.member`), or `<path>` for the whole file

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print `{target, tests: [{id, path, framework}]}` as JSON
      --cmd                        Print runnable commands (`cd <dir> && <runner> <tests>`) instead of ids
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk tests-for --help
```

## `yonk daemon`

Keep the test map warm so `yonk verify --list` answers in milliseconds

```text
Usage: yonk daemon [OPTIONS]

Options:
      --dry-run                      Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --stop                         Stop the daemon of this repository
      --status                       Report whether a daemon is running for this repository (exit 1 if not)
      --detach                       Start in the background and return once it answers
      --idle-timeout <IDLE_TIMEOUT>  Exit after this many seconds without a request (0: never) [default: 1800]
      --output-mode <OUTPUT_MODE>    Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>              Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>              Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                         Print help
```

Example:

```bash
yonk daemon --help
```

## `yonk status`

Changed entities in the worktree vs HEAD, one line per file (untracked and conflicted too)

```text
Usage: yonk status [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the status as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk status --json
```

## `yonk audit`

List and filter the audit log of agent merges (`--agent`, `--since`, `--path`), or `verify` its hash chain (exits 1 if tampered)

```text
Usage: yonk audit [OPTIONS]
       yonk audit <COMMAND>

Commands:
  verify  Check the hash chain end to end, and the head anchored in the git ref refs/yonk/audit-head (catches a full rewrite); exits 1 and names the first bad record if it is broken
  help    Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --since <TIME>               Only records at or after this time: unix seconds, a UTC date (`2026-12-01`, `2026-12-01T09:30:00Z`) or an age (`90m`, `24h`, `7d`, `2w`)
      --until <TIME>               Only records before this time (same formats as --since)
      --agent <AGENT>              Only records by this agent (or, for collisions, involving it)
      --path <PATH>                Only records touching this file, or any file under this directory
      --kind <KIND>                Only records of this kind: landing, merge or collision
      --limit <N>                  Keep only the newest N matches
      --json                       Print one `yonk/audit` JSON document: the stored records, hashes included, under `records`
      --log <FILE>                 Read this log file instead of the repo's `<git-common-dir>/yonk/audit.jsonl`
      --remote <REMOTE>            Read the log that `yonk queue run --record` keeps on this remote, in `refs/yonk/audit`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk audit --help
```

## `yonk audit verify`

Check the hash chain end to end, and the head anchored in the git ref refs/yonk/audit-head (catches a full rewrite); exits 1 and names the first bad record if it is broken

```text
Usage: yonk audit verify [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the result as JSON
      --log <FILE>                 Verify this log file instead of the repo's `<git-common-dir>/yonk/audit.jsonl`
      --remote <REMOTE>            Verify the log that `yonk queue run --record` keeps on this remote, in `refs/yonk/audit`, also against its history and what this clone saw there before
      --partial                    With --log: the file may start at any record, like an export of a period. Hashes, chain and sequence numbers are checked from its first record on; nothing before it is
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk audit verify --help
```

## `yonk policy`

Run the policy rules (`.yonk/policy.json` on the base) on a branch's changes: `yonk policy check --base <rev>`. Exits 1 on deny

```text
Usage: yonk policy [OPTIONS] <COMMAND>

Commands:
  check  Evaluate the policy on the changes `--head` made since it forked from `--base`. Exits 1 on deny
  help   Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk policy --help
```

## `yonk policy check`

Evaluate the policy on the changes `--head` made since it forked from `--base`. Exits 1 on deny

```text
Usage: yonk policy check [OPTIONS] --base <REV>

Options:
      --base <REV>                 The branch the change lands on (e.g. `origin/main`). The policy is read from here
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --head <REV>                 The branch or commit to check [default: HEAD]
      --actor <ACTOR>              Who made the change [default: agent] [possible values: agent, human, bot]
      --action <ACTION>            What the actor is doing [default: merge] [possible values: merge, push]
      --config <FILE>              Read the policy from this file instead of `.yonk/policy.json` on `--base`
      --history <N>                Judge the last N changes that landed on `--base` (first parents) with one policy, and count what it would have allowed, denied or sent to review, for each rule. Exits 0 whatever it finds
      --agent-authors <GLOB>       With `--history`: a change is an agent's when its author, or a `Co-authored-by` line, matches this glob (`*` and `?`, any case; the name, the email or `Name <email>`), else a human's. Can be repeated
      --json                       Print the decision as JSON
      --repo <DIR>                 Repository to check (default: the current directory) [default: .]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk policy check --help
```

## `yonk ci`

Run the .yonk/ci.toml pipeline on a change: claim, env, check, verify, policy, run

```text
Usage: yonk ci [OPTIONS] <COMMAND>

Commands:
  init     Write a starting pipeline to .yonk/ci.toml
  plan     Print the pipeline of .yonk/ci.toml
  run      Run the pipeline on the change `--head` made since it forked from main. Exits 1 when a required step fails, and 0 without landing the change when the queue is paused
  savings  From GitHub's run history: which workflows cost a lot and catch almost nothing by themselves, what running them less often saves, and how many runs and minutes each landed pull request took. Changes nothing; needs `gh`
  help     Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --repo <DIR>                 The repository (default: the current directory)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk ci --help
```

## `yonk ci init`

Write a starting pipeline to .yonk/ci.toml

```text
Usage: yonk ci init [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --force                      Overwrite an existing config; with --workflow, only the workflow
      --workflow                   Write .github/workflows/yonk-ci.yml, which runs `yonk ci run` on pull requests, and the config if it is missing
      --repo <DIR>                 The repository (default: the current directory)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk ci init --help
```

## `yonk ci plan`

Print the pipeline of .yonk/ci.toml

```text
Usage: yonk ci plan [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print JSON
      --repo <DIR>                 The repository (default: the current directory)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk ci plan --help
```

## `yonk ci run`

Run the pipeline on the change `--head` made since it forked from main. Exits 1 when a required step fails, and 0 without landing the change when the queue is paused

```text
Usage: yonk ci run [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --head <REV>                 The change's head commit or branch [default: HEAD]
      --branch <BRANCH>            The change's branch name (default: `--head` if it is a branch, else the current one)
      --agent <AGENT>              Agent id for claims (default: $YONK_AGENT_ID, else $YONK_AGENT, else the worktree path and this clone's id)
      --actor <ACTOR>              Who made the change, for the policy and queue steps [default: agent] [possible values: agent, human, bot]
      --repo <DIR>                 The repository (default: the current directory)
      --strict                     Fail the check step on any finding, a function both sides edited included
      --json                       Print the report as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk ci run --help
```

## `yonk ci savings`

From GitHub's run history: which workflows cost a lot and catch almost nothing by themselves, what running them less often saves, and how many runs and minutes each landed pull request took. Changes nothing; needs `gh`

```text
Usage: yonk ci savings [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --github <OWNER/NAME>        The repository on GitHub (default: the one `origin` points to)
      --days <N>                   How many days of runs to read [default: 14]
      --every <HOURS>              Hours between runs of the workflows that catch almost nothing: 1, 2, 3, 4, 6, 8, 12 or 24 [default: 6]
      --sample <N>                 Runs per workflow whose jobs are read to work out its cost [default: 40]
      --before <YYYY-MM-DD>        Compare the pull requests that landed before this day (UTC) with those from it on
      --repo <DIR>                 The repository (default: the current directory)
      --from <FILE>                Read the history from a file written by --save instead of GitHub
      --save <FILE>                Also write the history to a file
      --json                       Print one `yonk/ci-savings` JSON document (see `schemas/ci-savings.schema.json`)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk ci savings --help
```

## `yonk queue`

Merge queue: batch non-overlapping PRs, test the merge, land it

```text
Usage: yonk queue [OPTIONS] <COMMAND>

Commands:
  init     Write the GitHub workflow that runs the queue, .github/workflows/yonk-queue.yml. The main branch, the toolchains and the test command come from this repository; without tests to run it stops
  enqueue  Add a PR to the queue (again, after a new push: it goes to the back)
  dequeue  Take a PR out of the queue
  pause    Stop landing, such as for a release or an incident. PRs can still join and leave the queue and keep their order, but `run` starts no batch and lands nothing until `yonk queue resume`, on every machine. A batch that is being tested may finish its test; if it passes, it is tested again after the resume
  resume   Let a paused queue land again. Start `yonk queue run` then: this doesn't
  status   Show the queue, the next batch and recent events
  stats    Show what the queue did over a period: the PRs that landed and in how many batches, those sent back and why, retries, how long main was held as broken, and the time from queued to landed
  recheck  Merge past landings of main again with this yonk and list those that come out differently. Changes no ref, worktree or index. Exit 1 if one differs
  wait     Wait until a PR has landed, or print why it was ejected. Exits 0 when it landed, 1 when it left the queue without landing, 2 on an error (such as a PR that was never queued) and 3 on `--timeout`
  run      Build, test and land batches until the queue is empty. Exits 0 when done or when the queue is paused, 2 on an error, 3 when PRs are held because main fails its own tests and 4 when the tests could not run (see `--test-cmd`)
  help     Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue --help
```

## `yonk queue init`

Write the GitHub workflow that runs the queue, .github/workflows/yonk-queue.yml. The main branch, the toolchains and the test command come from this repository; without tests to run it stops

```text
Usage: yonk queue init [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --force                      Replace the workflow if there is one
      --test-cmd <CMD>             Shell command that tests a merge, instead of the installs this repository needs and `yonk verify`. It runs in a fresh worktree, so it must install what the tests need
      --test-workflow <FILE>       Test each merge with this workflow of the repository, such as `ci.yml`, instead of a command: the job that can push to main then runs no pull request code. It needs a `workflow_dispatch` trigger
      --app-client-id <ID>         Land as this GitHub App of your organization, with no stored key: the workflow gets the App's token with its own OIDC token (in GitHub's public preview). For a protected main; needs `--test-workflow`
      --watch-only                 Write a trial: each pull request's comment says what would have happened, and nothing lands
      --from-mergify [<PATH>]      Write the queue that a Mergify configuration file asks for, as a trial, and list what is carried over, done another way and not possible. Reads PATH, or else Mergify's own file in the repository
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue init --help
```

## `yonk queue enqueue`

Add a PR to the queue (again, after a new push: it goes to the back)

```text
Usage: yonk queue enqueue [OPTIONS] --pr <PR>

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --pr <PR>                    PR number
      --head <HEAD>                The PR's head commit [default: HEAD]
      --front                      For an urgent PR: put it ahead of the queued PRs and of the halves of a split batch, to be built next, with the same tests. The batch being tested is not interrupted, and urgent PRs keep their order of arrival
      --title <TITLE>              The PR's title, for its commit with `run --method squash` [default: the subject of its first commit]
      --actor <ACTOR>              Who made the change, for the rules of `.yonk/policy.json`. The queue takes your word for it [default: agent] [possible values: agent, human, bot]
      --by <NAME>                  Who queues it, such as a login, for the entries of `run --record`. The queue takes your word for it [default: only what `--actor` says]
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue enqueue --help
```

## `yonk queue dequeue`

Take a PR out of the queue

```text
Usage: yonk queue dequeue [OPTIONS] --pr <PR>

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --pr <PR>
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue dequeue --help
```

## `yonk queue pause`

Stop landing, such as for a release or an incident. PRs can still join and leave the queue and keep their order, but `run` starts no batch and lands nothing until `yonk queue resume`, on every machine. A batch that is being tested may finish its test; if it passes, it is tested again after the resume

```text
Usage: yonk queue pause [OPTIONS] --reason <TEXT>

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --reason <TEXT>              Why, in one line. `status`, `wait`, `run` and the comments on the pull requests say it
      --drain                      Still land the PRs that are queued now, at their heads of now; only those that join later wait. Pausing a draining queue with `--drain` again adds none
      --by <NAME>                  Who pauses it [default: Git's user.name]
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue pause --help
```

## `yonk queue resume`

Let a paused queue land again. Start `yonk queue run` then: this doesn't

```text
Usage: yonk queue resume [OPTIONS]

Options:
      --by <NAME>                  Who resumes it [default: Git's user.name]
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue resume --help
```

## `yonk queue status`

Show the queue, the next batch and recent events

```text
Usage: yonk queue status [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --pr <N>                     Show only this PR, and why it failed if it was ejected: the stage, the failing tests, the end of the log and what it clashed with. The queue keeps this for the last 50 ejected PRs in `refs/yonk/queue`, where anyone who can read the repository can read it. What looks like a secret is removed from the log first, but that can miss some: don't print secrets in tests
      --mine                       Show what became of the PRs this agent queued from this clone: landed and as which commit, sent back and why, or still queued. A PR that left the queue is shown once, then forgotten (not with `--dry-run`, `--budget` or `--cursor`). Prints nothing if there is none. The agent is $YONK_AGENT_ID, else $YONK_AGENT, else the worktree's `yonk.agent` setting, else the worktree path
      --json                       Print JSON
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue status --help
```

## `yonk queue stats`

Show what the queue did over a period: the PRs that landed and in how many batches, those sent back and why, retries, how long main was held as broken, and the time from queued to landed

```text
Usage: yonk queue stats [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --since <PERIOD>             How far back to look: a number and `m`, `h`, `d` or `w`, such as `12h` [default: 7d]
      --json                       Print JSON
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue stats --help
```

## `yonk queue recheck`

Merge past landings of main again with this yonk and list those that come out differently. Changes no ref, worktree or index. Exit 1 if one differs

```text
Usage: yonk queue recheck [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --since <DATE|COMMIT>        Only the landings after this commit, or since this date (YYYY-MM-DD, or such as `2 weeks ago`)
      --only-version <TEXT>        Only the landings whose `Yonk-Version` line holds this text. Landings without the line are left out, and counted
      --json                       One line of JSON
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue recheck --help
```

## `yonk queue wait`

Wait until a PR has landed, or print why it was ejected. Exits 0 when it landed, 1 when it left the queue without landing, 2 on an error (such as a PR that was never queued) and 3 on `--timeout`

```text
Usage: yonk queue wait [OPTIONS] --pr <PR>

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --pr <PR>                    PR number
      --timeout <SECS>             Stop waiting after this many seconds [default: no limit]
      --join-timeout <SECS>        If the PR isn't queued yet, wait up to this many seconds for it to join, then for its outcome. The two are told apart by the queue's history: only a stay in the queue at or after the first read of this wait counts, so an earlier result is ignored, also one that came just before the wait started. `--timeout` still limits the whole wait
      --json                       Print JSON
  -C, --repo <REPO>                The repository (default: the current directory)
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue wait --help
```

## `yonk queue run`

Build, test and land batches until the queue is empty. Exits 0 when done or when the queue is paused, 2 on an error, 3 when PRs are held because main fails its own tests and 4 when the tests could not run (see `--test-cmd`)

```text
Usage: yonk queue run [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --test-cmd <TEST_CMD>        Shell command that tests a candidate, run in a worktree of it with `YONK_QUEUE_BASE` (the main it was built on), `YONK_QUEUE_CANDIDATE` and `YONK_QUEUE_PRS` set. Exit code 0 passes and any other fails, but 75 means that it could not test, such as when CI is down: nobody is sent back, every PR keeps its place, and the batch is tried again after 30 s and 60 s; then the run ends with exit code 4. 78 means that the command is set up wrong: the run stops with an error [default: yonk verify --base "$YONK_QUEUE_BASE"]
      --quick-cmd <CMD>            Shell command for a quick check, such as `npm run typecheck`, run like the test command: on each PR alone on main before it joins a batch, and on the batch before its tests. A PR that fails it is ejected without a full test run. `--retries`, `--test-timeout` and the exit codes 75 and 78 apply to it too [default: no quick check]
      --retries <N>                Test a PR that failed on its own up to this many more times before ejecting it; if a run passes, it lands and is reported as flaky [default: 1]
      --test-timeout <SECS>        Stop the test command and everything it started after this many seconds; the run counts as failed [default: no limit]. With a limit, Ctrl-C stops the queue but not a test command that is running, except with `--parallel` or `--stop-after`, where it stops them all
      --max-batch <MAX_BATCH>      Most PRs in one batch [default: 8]
      --max-steps <MAX_STEPS>      Stop after this many steps (builds), even if PRs remain. With `--parallel`, every batch that is started counts, also one that is cancelled later [default: 100]
      --stop-after <SECS>          Start no new batch once this many seconds have passed, such as when the key to push with lasts only an hour. The batch being tested goes on if the last full test fits in what is left: a fifth of SECS more, so 10 minutes after 3000. With no earlier test it goes on too. Else its tests are stopped, nobody is sent back and every PR keeps its place. The run says how many wait and exits 0. Ctrl-C then stops the test commands too [default: no limit]
      --parallel <N>               Test up to N batches at once, each built on the one before it, so that it lands with no rebuild if that one passes; if it fails, the later runs are thrown away. The test commands run side by side on this machine, each with `YONK_QUEUE_SLOT` (0 to N-1): give them their own ports, databases and build directories. Suggested: at most 4. `--once` and `--watch-only` test one batch at a time [default: 1]
      --adaptive-batch             Make batches, and with `--parallel` the number tested at once, smaller while pull requests often fail their tests: from the last 20 that landed or failed them. `--max-batch` and `--parallel` stay the ceilings
      --once                       Run one step only
  -C, --repo <REPO>                The repository (default: the current directory)
      --method <METHOD>            How PRs land: `merge` keeps their commits under one merge commit each; `squash` puts one commit per PR on main, with its title, number and `Co-authored-by` lines. The tests run on those commits [default: merge] [possible values: merge, squash]
      --ci-changes <CI_CHANGES>    What to do with a PR that changes files in `.github/workflows/` or `.github/actions/`, so that a workflow testing it would run in the PR's own version. `allow` lands it like any other and says so; `send-back` ejects it before any test, for a person to land by hand, also when the files can't be compared with main's [default: allow] [possible values: allow, send-back]
      --remote <REMOTE>            Fetch and push the queue, main and PR heads through this remote (default: work on local refs only)
      --main <MAIN>                The branch PRs land on [default: main]
      --reviews <FILE>             What GitHub answered about the reviews of the queued PRs, one JSON object per line: the GitHub Action writes this file. A PR that a `review` rule of `.yonk/policy.json` matches then waits in its place until a person has approved its head, also when the file says nothing about it [default: such a PR is ejected]
      --verify-cmd <CMD>           Shell command that confirms the queued PRs, such as one that asks GitHub: whoever can push can write the queue, so an entry alone proves nothing. It runs when a batch is built, before any code of the PRs, and again right before the push, with `{"target":"main","entries":[{"pr":7,"head":"<commit>"}]}` on stdin. It answers with the entries to eject: `{"drop":[{"pr":7,"head":"<commit>","reason":"..."}]}`; an empty list confirms them all. Exit code 75 means that it could not find out: nothing lands, nobody is ejected, and the batch is tried again as for `--test-cmd`. Any other failure or answer stops the run with an error. `YONK_QUEUE_VERIFY_TOKEN` is passed on to this command only [default: the queue is trusted]
      --strict-check               Eject PRs that `yonk check` finds would break main
      --watch-only                 Try the queue: build and test as usual, and print what would land and what would be sent back, and why. Main, the queue and the pull requests stay as they are. The test commands do run
      --fix-command <CMD>          Shell command, such as your coding agent, that may repair a PR sent back for a conflict, a finding or failed tests. It runs in a throwaway worktree of the PR's head, with what `status --pr N --json` prints on stdin and `YONK_QUEUE_BASE` set to main. If it exits 0 with new commits, they are pushed to the PR's branch (never forced) and queued again. Once per PR until a person queues it again; not for forks. It runs the PR's code with the rights of this job. Needs `--remote` [default: no repairs]
      --fix-timeout <SECS>         Stop the fix command and everything it started after this many seconds [default: 900]
      --report-url <URL>           After each batch, post its result to this address, on a server you choose: commit ids, pull request numbers, the result and times, and no code or logs. It is signed with a GitHub Actions OIDC token for that audience, so it needs `id-token: write`; the test commands don't get that right. A report that fails, or takes over 10 seconds, is a warning and changes nothing. With `--watch-only`, it posts what would have become of each batch, marked `watch_only`; for a PR that would be sent back, also `conflict`, `check` or `tests`, and the numbers of the PRs it clashes with
      --record                     Write one entry to the audit log for each PR that lands or is sent back: who queued it, the branches, the commit, the files, each check with its result and time, and the policy rules that applied; no code, diff or test output. Without `--remote` it is the log of this repository. With it, the log is in `refs/yonk/audit` there, and is pushed together with main: neither moves without the other. A log that was tampered with stops the run. `yonk audit` reads it. Ignored with `--watch-only`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk queue run --help
```

## `yonk sync`

Catch up with main: fetch, merge (or `--rebase`) with the yonk driver, re-run the semantic checks. Exits 1 on conflicts or breaks

```text
Usage: yonk sync [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --remote <NAME>              Remote to fetch from (and, for `land`, push to) [default: origin]
      --onto <BRANCH>              Branch to catch up with. Default: the remote's default branch (`<remote>/HEAD`), else `main`
      --rebase                     Rebase onto the upstream instead of merging it
      --save                       On a dirty tree: stash the changes first and restore them at the end (without it, a dirty tree is refused)
      --json                       Print the report as one JSON document
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk sync --help
```

## `yonk sync-pr`

For CI: merge the base into a PR branch with the yonk driver in a temp worktree, run `yonk check`, push only a clean merge (never forced). Exits 1 on conflicts (files listed) or breaks

```text
Usage: yonk sync-pr [OPTIONS] <BRANCH>

Arguments:
  <BRANCH>  The PR's head branch (a branch on `--remote`)

Options:
      --base <BRANCH>              Branch to merge in. Default: the remote's default branch (`<remote>/HEAD`), else `main`
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --remote <NAME>              Remote to fetch from and push to [default: origin]
      --no-push                    Merge and check, but don't push
      --json                       Print the result as a `yonk/sync-pr` JSON document
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk sync-pr --help
```

## `yonk land`

Ship the branch: sync, run the `[land] check`, push (never forced), open or update the PR via gh. `--dry-run` prints the plan

```text
Usage: yonk land [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --remote <NAME>              Remote to fetch from (and, for `land`, push to) [default: origin]
      --onto <BRANCH>              Branch to catch up with. Default: the remote's default branch (`<remote>/HEAD`), else `main`
      --rebase                     Rebase onto the upstream instead of merging it
      --save                       On a dirty tree: stash the changes first and restore them at the end (without it, a dirty tree is refused)
      --json                       Print the report as one JSON document
      --no-pr                      Push only: don't open or update a PR with `gh`
      --bead <ID>                  Bead id for the PR's `Bead:` line. Default: from an `agent/<id>` branch
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk land --help
```

## `yonk report`

Bundle the files of a bad merge (base, ours, theirs, results) into a redacted repro for an issue; no path: every conflicted file

```text
Usage: yonk report [OPTIONS] [PATH]...

Arguments:
  [PATH]...  The files that merged badly, as paths in the repo. Default: every conflicted file of the merge in progress, else every file both sides changed

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --merge <SHA>                The merge commit that produced it. Default: the merge in progress, else `HEAD`
  -o, --out <PATH>                 Where to write: a `.tar.gz`/`.tgz` file, or a directory for any other path [default: yonk-report.tar.gz]
      --no-redact                  Keep the code as it is. Without this, identifiers, strings and comments are redacted
      --redact                     Redact identifiers, strings and comments (the default)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk report --help
```

## `yonk refactor`

Rename a function or change its signature, rewriting every caller; records a `Yonk-Refactor:` trailer replayed at merge

```text
Usage: yonk refactor [OPTIONS] [KIND] [FILE::NAME] [NEW_NAME]

Arguments:
  [KIND]
          The operation: rename the function, or change its signature

          Possible values:
          - rename:    `rename <FILE>::<NAME> <NEW_NAME>`
          - signature: `signature <FILE>::<NAME>` with --add/--remove/--move

  [FILE::NAME]
          The function, as `<FILE>::<NAME>`; FILE is relative to the current directory

  [NEW_NAME]
          For `rename`: the new name

Options:
      --add <INDEX> <PARAM> <ARG>
          signature: insert parameter PARAM (e.g. 'ctx: Ctx') at INDEX; every call passes ARG there

      --dry-run
          Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`

      --remove <INDEX>
          signature: remove the parameter at INDEX and its argument

      --move <FROM> <TO>
          signature: move the parameter at FROM to TO, and the arguments with it

      --op-json <JSON>
          The whole operation as JSON, as in a `Yonk-Refactor:` trailer (file repository-relative), instead of KIND and FILE::NAME

      --json
          Print the result as one JSON document (`yonk/refactor`)

      --commit
          Stage the rewritten files and commit them with the trailer. Refused when other changes are already staged

  -m, --message <SUBJECT>
          With --commit: the commit subject (default `refactor: <summary>`)

      --output-mode <OUTPUT_MODE>
          Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output

          [default: auto]
          [possible values: auto, human, agent]

      --budget <TOKENS>
          Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest

      --cursor <CURSOR>
          Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments

  -h, --help
          Print help (see a summary with '-h')

Examples:
  yonk refactor rename src/lib.ts::foo bar
  yonk refactor signature pkg/run.go::Run --add 0 'ctx context.Context' 'context.TODO()' --remove 2
  yonk refactor --op-json '{"op":"rename","file":"src/lib.ts","symbol":"foo","to":"bar"}'

Signature changes apply in command-line order, each to the parameter list the
previous one left; indexes count from 0. Every file is rewritten or none is.

The refactor is recorded as a `Yonk-Refactor: {...}` commit trailer. --commit
writes it; otherwise put the printed trailer line in your commit message. When
another branch is merged, Yonk replays the recorded refactor onto the callers
that branch added, so they don't break.

Exit codes: 0 done, 1 refused (the reason is printed; nothing written), 2 usage.
```

Example:

```bash
yonk refactor signature src/api.ts::load --add 0 'ctx: Ctx' 'ctx' --commit
```

## `yonk capabilities`

For agents: every command's flags, exit codes, error codes and whether it changes files (`--json`)

```text
Usage: yonk capabilities [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the `yonk/capabilities` JSON document (see docs/EMBEDDING.md)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk capabilities --help
```

## `yonk lock`

After a lockfile conflict: `yonk lock fix` prints the command that regenerates each lockfile with its package manager

```text
Usage: yonk lock [OPTIONS] <COMMAND>

Commands:
  fix   Print the command that regenerates each lockfile (`<path>  <command>`); runs nothing. Exits 1 if none found
  help  Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk lock --help
```

## `yonk lock fix`

Print the command that regenerates each lockfile (`<path>  <command>`); runs nothing. Exits 1 if none found

```text
Usage: yonk lock fix [OPTIONS] [PATHS]...

Arguments:
  [PATHS]...  Lockfiles, or directories to search (default: the current directory)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print one `yonk/lock-fix` JSON document instead of text (see `schemas/lock-fix.schema.json`)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk lock fix --help
```

## `yonk completions`

Print a shell completion script: `yonk completions bash|zsh|fish|powershell`

```text
Usage: yonk completions [OPTIONS] <SHELL>

Arguments:
  <SHELL>  The shell: bash, zsh, fish or powershell [possible values: bash, zsh, fish, powershell]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk completions --help
```

## `yonk why`

After a merge stops with conflicts: per conflicted file, why yonk left it (reason, entity or key) and the next step

```text
Usage: yonk why [OPTIONS] [PATHS]...

Arguments:
  [PATHS]...  Conflicted files, or directories holding them (default: every unmerged path)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print one `yonk/why` JSON document instead of text (see `schemas/why.schema.json`)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk why --help
```

## `yonk conflicts`

After a conflicted merge: list the open conflict packets, or show one in full with `yonk conflicts <path>` (the conflicted functions, each block's ours/base/theirs and both sides' commit subjects)

```text
Usage: yonk conflicts [OPTIONS] [PATHS]...

Arguments:
  [PATHS]...  Show these files' packets in full, or those of files under these directories (default: list every open packet)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print one `yonk/conflicts` JSON document (see `schemas/conflicts.schema.json`)
      --max-bytes <BYTES>          Trim each packet to about this many bytes of JSON: callers go first, then findings; the conflicting texts are never cut
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk conflicts --help
```

## `yonk resolve`

After a conflicted merge: fix one conflicted function (`<path>::<entity> --with <file|->`, `--take ours|theirs|union`, or `--resolver <cmd>`), or several by short id (`<path> c1=ours c2=@fix.py`), re-check the file, stage it once clean. Exits 2 with reasons as JSON if refused

```text
Usage: yonk resolve [OPTIONS] <TARGET> [ID=FIX]...

Arguments:
  <TARGET>     `<path>::<entity>` (as `yonk conflicts` lists it, or its short id `<path>::c1`), or just `<path>` with `--resolver` or short-id fixes
  [ID=FIX]...  Fixes by the short ids `yonk conflicts <path>` shows: `c1=ours`, `c2=theirs`, `c3=union`, `c4=@fix.py` (`@-`: stdin), or `c5='<text>'`

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --with <FILE|->              The entity's new text: a file, or `-` for stdin
      --take <TAKE>                Take one side as is; `union` keeps both sides' lines (imports only) [possible values: ours, theirs, union]
      --resolver <CMD>             Command that reads the entity's conflict packet on stdin and prints the fix; run through the shell
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk resolve --help
```

## `yonk env`

Per-worktree services from docker-compose, on ports unique to the branch

```text
Usage: yonk env [OPTIONS] <COMMAND>

Commands:
  hook    Reconcile linked worktrees after a Git event (best effort)
  hooks   Manage automatic worktree environment hooks
  up      Start this worktree's compose services on ports unique to its branch
  down    Stop this worktree's compose services
  router  Serve each branch's app at http://<branch>.localhost:<port>/
  help    Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk env --help
```

## `yonk env hook`

Reconcile linked worktrees after a Git event (best effort)

```text
Usage: yonk env hook [OPTIONS] [ARGS]...

Arguments:
  [ARGS]...

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk env hook --help
```

## `yonk env hooks`

Manage automatic worktree environment hooks

```text
Usage: yonk env hooks [OPTIONS] <COMMAND>

Commands:
  install    Install automatic environment reconciliation
  uninstall  Remove Yonk environment hook blocks
  help       Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk env hooks --help
```

## `yonk env hooks install`

Install automatic environment reconciliation

```text
Usage: yonk env hooks install [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk env hooks install --help
```

## `yonk env hooks uninstall`

Remove Yonk environment hook blocks

```text
Usage: yonk env hooks uninstall [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk env hooks uninstall --help
```

## `yonk env up`

Start this worktree's compose services on ports unique to its branch

```text
Usage: yonk env up [OPTIONS]

Options:
  -f, --file <FILES>               Compose file(s) (default: compose.yaml / docker-compose.yml in the worktree root)
      --branch <BRANCH>            Environment branch (default: the worktree's current branch)
      --dry-run                    Print the plan without reserving ports or starting anything
      --json                       Print the plan as JSON
      --port-base <PORT_BASE>      First host port to allocate from [default: 20000]
      --port-span <PORT_SPAN>      Number of host ports to allocate from [default: 10000]
      --no-db                      Don't create the worktree's own Postgres database
      --router-port <ROUTER_PORT>  Port `yonk env router` listens on, for the printed router URL [default: 7357]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk env up --help
```

## `yonk env down`

Stop this worktree's compose services

```text
Usage: yonk env down [OPTIONS]

Options:
      --branch <BRANCH>            Environment branch (default: the worktree's current branch)
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --release                    Also free the branch's reserved host ports (it gets new ones next time), even if docker is missing or stopping the containers fails
      --no-db                      Don't drop the worktree's own Postgres database
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk env down --help
```

## `yonk env router`

Serve each branch's app at http://<branch>.localhost:<port>/

```text
Usage: yonk env router [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --port <PORT>                Port to listen on (not 7000 or 5000: macOS AirPlay Receiver holds those) [default: 7357]
      --bind <BIND>                Address to listen on; the default serves this machine only [default: 127.0.0.1]
      --service <SERVICE>          Compose service that serves each branch's app (default: guessed: web, app, frontend, ...)
      --list                       Print the routes and exit instead of serving
      --json                       With --list, print the routes as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk env router --help
```

## `yonk run`

Run a test command, print only the exit code, a summary and each failing test's first error lines: `yonk run -- cargo test`. Exits with the command's code

```text
Usage: yonk run [OPTIONS] <COMMAND>...

Arguments:
  <COMMAND>...  The test command and its arguments, after `--` (e.g. `-- cargo test -p core`)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print one `yonk/run` JSON document instead of text (see `schemas/run.schema.json`)
      --lines <N>                  Error lines kept per failing test [default: 8]
      --tail <N>                   Output lines kept when no failing test can be named (unknown runner, build error) [default: 40]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk run --help
```

## `yonk restack`

Rebase a stack of branches onto a moved base with the Yonk driver; never pushes

```text
Usage: yonk restack [OPTIONS] [BRANCHES]...

Arguments:
  [BRANCHES]...  Branches to restack, bottom of the stack first. With `--stack`: the top branch (default: the current branch)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --stack                      Find the stack by following each branch's upstream (`branch.<b>.merge` with `branch.<b>.remote = .`) down to `--onto` or a remote branch
      --onto <REF>                 New base of the bottom branch (default: `main`, or with `--stack` the bottom branch's remote upstream)
      --json                       Print the result as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk restack --help
```

## `yonk diff`

A diff by function: per file, the entities added, deleted, modified or renamed, with +/- lines; `--entity <path>::<name>` opens one

```text
Usage: yonk diff [OPTIONS] [RANGE] [-- <PATH>...]

Arguments:
  [RANGE]    What to compare: `<rev>` (with the worktree), `<a>..<b>` or `<a>...<b>`. Default: the index with the worktree, as `git diff`
  [PATH]...  Limit the diff to these paths (after `--`)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --staged                     Compare HEAD (or `<rev>`) with the index: what `git commit` would record [alias: --cached]
      --entity <PATH::NAME>        Open one changed entity: `<path>::<name>` (members as `Class.member`). Prints its old and new text, or tight hunks when it is long
      --full                       With `--entity`: always print the whole old and new text
      --json                       Print the diff as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk diff --help
```

## `yonk plan`

Before work starts: predict which tasks in a list touch the same functions and suggest an order (`--json`)

```text
Usage: yonk plan [OPTIONS] --tasks <TASKS>

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --tasks <TASKS>              Task list: JSON (`[{"title", "paths", "symbols"}]` or `{"tasks": [...]}`) or markdown (one list item per task, with `paths:` / `symbols:` lines). `-` reads standard input
      --repo <REPO>                Repository to index (default: the git top level of the current directory, else the current directory)
      --json                       Print the plan as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk plan --help
```

## `yonk orient`

Start of a session: branch, ahead/behind, changed entities, untracked count, other agents' claims on those files, open conflict packets, last 5 commits; in about 150 tokens (`--json`)

```text
Usage: yonk orient [OPTIONS]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print the brief as a `yonk/orient` JSON document
      --from-hook <HARNESS>        Print the brief as the JSON that this harness's session-start hook must return (for use as the hook's command) [possible values: gemini, cursor]
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk orient --help
```

## `yonk save`

Commit with intent: stage tracked changes (or `--staged`), add `Yonk-Entities:`, `Yonk-Intent:` and `Bead:` (`--bead`) trailers. Exits 1 if nothing to save

```text
Usage: yonk save [OPTIONS] <MESSAGE>

Arguments:
  <MESSAGE>  The commit message; its first line is the subject and, without `--intent`, the `Yonk-Intent:` trailer

Options:
      --bead <ID>                  The bead this commit belongs to (`Bead:` trailer)
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --intent <LINE>              The `Yonk-Intent:` line, when it should differ from the subject
      --staged                     Commit the index as it is instead of staging every tracked change
      --json                       Print the result as JSON
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk save --help
```

## `yonk undo`

Undo the last Yonk command that changed the repo (sync, land, save, resolve, setup): prints what changes, then restores HEAD, the branch, the index and the files; `N` goes N ops back, `--list` shows the log

```text
Usage: yonk undo [OPTIONS] [N]

Arguments:
  [N]  How many ops to undo: restore the state before the Nth most recent one [default: 1]

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --list                       List the op log (newest first) instead of undoing
      --json                       Print one `yonk/undo` JSON document (the log, or the plan and whether it was applied) instead of text
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk undo --help
```

## `yonk headsup`

Heads-up notes between agents: `scan` queues a note for each agent whose code uses a function you changed; bare, prints and delivers yours (`--peek`, `--json`); `--impact <path>::<fn>` lists who uses it before you change it

```text
Usage: yonk headsup [OPTIONS]
       yonk headsup <COMMAND>

Commands:
  scan  Find the other worktrees and branches whose code uses a function this worktree changed the contract of, and queue a note for each of their agents; prints how many notes went to which agent
  help  Print this message or the help of the given subcommand(s)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --peek                       Print the pending notes without marking them delivered
      --impact <PATH::ENTITY>      Before changing a contract: list the other worktrees and branches whose own code uses `<path>::<function>`
      --json                       Print a `yonk/headsup` JSON document (with --impact, its impact shape)
      --agent <AGENT>              Agent id whose notes to print (default: $YONK_AGENT_ID, else $YONK_AGENT, else the worktree's `yonk.agent` setting, else the worktree path)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk headsup --help
```

## `yonk headsup scan`

Find the other worktrees and branches whose code uses a function this worktree changed the contract of, and queue a note for each of their agents; prints how many notes went to which agent

```text
Usage: yonk headsup scan [OPTIONS] [PATHS]...

Arguments:
  [PATHS]...  Only report changes in these files (default: every changed file)

Options:
      --dry-run                    Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`
      --json                       Print a `yonk/headsup-scan` JSON document
      --agent <AGENT>              This agent's id, the sender of the notes (default as for `yonk headsup`)
      --default-branch <BRANCH>    The default branch (default: origin/HEAD's branch, else main, else master)
      --output-mode <OUTPUT_MODE>  Output for a person or an agent. `auto` picks agent output when stdout is not a terminal and an agent harness is detected (CLAUDECODE, CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1; YONK_AGENT=0 forces human output [default: auto] [possible values: auto, human, agent]
      --budget <TOKENS>            Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a line; a final `... truncated, N more; next: --cursor <c>` line says how to get the rest
      --cursor <CURSOR>            Resume output cut by `--budget`: pass the cursor its last line printed, with the same command and arguments
  -h, --help                       Print help
```

Example:

```bash
yonk headsup scan --help
```
