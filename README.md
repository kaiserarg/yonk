<p align="center">
  <img src="docs/social/social-preview.png" alt="yonk: semantic merge for parallel AI coding agents" width="720">
</p>

<h1 align="center">Git merges lines. Yonk merges functions.</h1>

<p align="center">
  <a href="https://github.com/kaiserarg/yonk/actions/workflows/ci.yml"><img src="https://github.com/kaiserarg/yonk/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="License: Apache-2.0"></a>
  <img src="https://img.shields.io/badge/status-pre--release-orange" alt="Status: pre-release">
  <img src="https://img.shields.io/badge/languages-TS%20%7C%20JS%20%7C%20Python%20%7C%20Go%20%7C%20Java%20%7C%20Rust-informational" alt="Languages">
</p>

Your agents write code function by function, but git merges it line by line.
**Yonk lets parallel agents read, edit, refactor and merge code by function**,
so ten agents can work on one repo without stepping on each other. It removes
the false conflicts git raises when two changes merely sit next to each other,
in code and in the lockfiles, manifests and changelogs around it, and it
catches the broken merges git lets through silently, before CI does.

**On 493 files that git left in conflict in real pull requests by AI agents,
Yonk merged 237. Mergiraf merged 178, weave 133.** All 237 of Yonk's results were
read one by one, and none was found wrong ([the numbers](#the-numbers)).

```bash
npm install -g yonk-cli
yonk demo
```

Other channels are in [Install](#install). Then try the
[60-second quickstart](docs/QUICKSTART.md): two agents, one file, a clean merge.

![yonk demo: 8 agent branches merged into main with plain git (3 conflicts, 1 silent break), then with Yonk (0 conflicts, the break flagged)](docs/assets/demo.gif)

Try it in your browser, nothing to install. The Codespace opens with `yonk`
on the `PATH`; run `yonk demo`:

[![Open in GitHub Codespaces](https://github.com/codespaces/badge.svg)](https://codespaces.new/kaiserarg/yonk?quickstart=1)

Or paste three versions of a file into the WebAssembly
[playground](https://kaiserarg.github.io/yonk/playground/): Yonk's merge engine
running in the page, with nothing uploaded.

More in motion: [the radar hook stopping an agent's edit](docs/assets/radar-hook.gif)
and [a real conflict, scoped to one function and fixed](docs/assets/conflict-fix.gif).

## Git vs Yonk, in one file

Two agents each add a function to the end of `cart.ts`. Neither touched the
other's code. This is what plain git gives you:

```diff
 export function total(items: Item[]): number {
   return items.reduce((sum, i) => sum + i.price, 0);
 }

+<<<<<<< ours
 export function addItem(cart: Cart, item: Item): void {
   cart.items.push(item);
+=======
 export function discount(cart: Cart, pct: number): number {
   return total(cart.items) * (1 - pct / 100);
+>>>>>>> theirs
 }
```

One agent stops, re-reads the file, burns tokens resolving markers, and may
quietly drop the other side's change. With Yonk as the merge driver, the same
merge is clean, because Yonk sees two new functions instead of two edits to
the same lines:

```ts
export function total(items: Item[]): number {
  return items.reduce((sum, i) => sum + i.price, 0);
}

export function addItem(cart: Cart, item: Item): void {
  cart.items.push(item);
}

export function discount(cart: Cart, pct: number): number {
  return total(cart.items) * (1 - pct / 100);
}
```

And when the merge *is* wrong, Yonk says so. If one branch renames
`formatPrice` to `formatMoney` while another adds a call to `formatPrice`,
git merges cleanly and the build breaks later. Yonk flags it at merge time:

```text
yonk flags src/receipt.ts: broken-reference: `formatPrice` was renamed or deleted
by ours, but theirs added 2 uses of it that the merge kept
```

Both outputs above are real runs of `git merge-file` and `yonk merge` (the
second is from `yonk demo`).

## Install

Yonk is in beta: these install `0.0.1-beta.1`. Pick whatever you already have;
every channel installs the same `yonk` binary at the same version.

| You have | Install | Notes |
| --- | --- | --- |
| Node 18+ | `npm install -g yonk-cli` | the command is `yonk`; to try it without installing, `npx yonk-cli demo` |
| a shell | `curl -fsSL https://raw.githubusercontent.com/kaiserarg/yonk/main/install.sh \| YONK_VERSION=0.0.1-beta.1 sh` | checksum-verified, into `~/.local/bin` |
| Windows PowerShell | `$env:YONK_VERSION='0.0.1-beta.1'; irm https://raw.githubusercontent.com/kaiserarg/yonk/main/install.ps1 \| iex` | checksum-verified, into `%LOCALAPPDATA%\yonk\bin`; Scoop and winget manifests are [in `packaging/`](packaging/README.md#windows), not yet in a bucket |
| Rust | `cargo install yonk --version 0.0.1-beta.1` | builds from source; `cargo binstall yonk@0.0.1-beta.1` downloads the release binary |

The script and cargo skip betas unless you name the version. To build the
newest code instead (a few minutes with a Rust toolchain):

```bash
cargo install --git https://github.com/kaiserarg/yonk yonk
# or, with Nix
nix run github:kaiserarg/yonk
```

Release binaries cover Linux, macOS and Windows, each on x64 and ARM64. The
npm package installs shell completions; anywhere else,
`yonk completions bash|zsh|fish|powershell` prints the script.

Packaging details: [`packaging/README.md`](packaging/README.md). Then, inside
any git repository:

```bash
yonk init --agent   # merge driver + merge-check hooks + agent hooks, skill and MCP server
yonk demo           # watch 8 scripted agent branches merge with git, then with yonk
yonk bench          # replay your repo's own past merges: "Yonk would have removed X of Y conflicts"
```

`yonk init` changes only what it lists in its receipt, a second run changes
nothing, `--dry-run` shows the plan, and `yonk init --undo` removes it again.

Claude Code users can instead get the skill, MCP server and radar hooks in every
repository from the [plugin](integrations/claude-plugin/README.md)
(`claude plugin install yonk --marketplace kaiserarg/yonk`, then `yonk setup`
per repository); use it or `yonk init --agent` for Claude Code, not both, or the
pre-edit radar hook runs twice.

## The numbers

**On agents' own pull requests, Yonk clears nearly half of git's conflicts, more
than any other merge tool we ran.** These are the 493 files git left conflicted
in agent pull requests from 18 repositories, VS Code, Next.js, Sentry, Grafana
and Supabase among them, replayed on December 30, 2026:

| Tool | Conflicts cleared | Source code only | Found wrong, of those read | Unclear |
| --- | ---: | ---: | ---: | ---: |
| **Yonk** | **237 of 493 (48%)** | **168 of 330 (51%)** | **0 of 237** | 2 |
| Mergiraf 0.20.0 | 178 (36%) | 155 (47%) | 20 of 155 | 5 |
| weave 0.7.1 | 133 (27%) | 110 (33%) | 4 of 122 | 0 |
| Git | 0 | 0 | | |

That is a third more conflicts cleared than Mergiraf, and 78% more than weave.
Claude, working for Yonk, read the results, and every verdict is public. Yonk's 2
unclear merges are an airbyte changelog that lists one version twice, because both
sides took the same number, and an mlflow workflow that runs the same lint twice.

**On merges people made, Yonk clears a third of git's conflicts.** We replayed the
newest 300 merges each of 20 popular repositories, such as Express, Nest, Flask,
NumPy, Prometheus and Terraform, on December 21, 2026:

| | |
| --- | --- |
| **5,989** | real merges replayed, once with git and once with Yonk |
| **284 of 849** | conflicted files Yonk merged cleanly (33%): changelogs, config files, source code and lockfiles |
| **161 of 350** | conflicted files cleared in Express alone (46%) |
| **0** | conflicts Yonk added to a file git had merged correctly |
| **4** | files git merged into broken code without a word, which Yonk stopped |
| **6.6 ms** | median time to merge a conflicted file |

Every run, with its commits, commands and verdicts, is in
[`docs/BENCHMARK.md`](docs/BENCHMARK.md). Run `yonk bench` to get the number for
your own repo.

**Agents that edit by function land the edit.** In the
[edit benchmark](docs/bench/EDIT.md), `yonk edit` landed the intended change on
10,105 of 10,107 functions and refused the other 2 as ambiguous names, with no
wrong result. Exact search-and-replace (how agents edit today) breaks whenever
the agent's copy of the text drifts: every Go function under tab drift, every
method under dedent. It also sends about half the bytes when an agent
rewrites a whole function.

## Token savings

Agents that use Yonk read and write less. We counted with real tokenizers on
five of the benchmark repositories (express, flask, Chart.js, nest, Prometheus):

| Task | Without Yonk | With Yonk | Result |
| --- | ---: | ---: | --- |
| Resolve the conflicts in 1,500 merges (hunks only) | 4.20M | 2.73M | **35% fewer** |
| Read one function (median) | 5,793 (whole file) | 162 (`yonk show`) | **36x fewer** |
| Rename a function (median, 4 edits) | 497 (grep + an edit per site) | 99 (`yonk refactor`) | **5x fewer** |
| Rewrite a whole function (median) | 254 (search-and-replace) | 161 (`yonk edit replace`) | **37% fewer** |

The 203 files Yonk merged cleanly would have cost an agent 0.93M to 3.01M tokens
to resolve. Every task we measured is in
[`docs/bench/TOKENS.md`](docs/bench/TOKENS.md); reproduce it with
`bench/tokens/run.sh`.

[Session overhead](docs/AGENT_TOKENS.md#per-session-cost) fell from about 2,600 tokens for Codex instructions alone on Dec 14 to 974 including MCP, and from about 3,100 for Claude Code MCP to 796 including skill metadata. The on-demand skill grew from about 2,900 to 3,374 tokens.

## What you get

### Merge by function

`yonk setup` (or `yonk init`) registers Yonk as git's merge driver, so
`git merge`, `rebase`, `cherry-pick`, `pull --rebase` and `stash pop` all go
through it. Each version of a file is parsed once with tree-sitter, functions,
classes and methods (and the members of Go structs and interfaces and of
TypeScript interfaces and enums) are matched across base, ours and theirs,
renames and moves included, and merged one by one. Jujutsu users run
`jj resolve --tool yonk` ([guide](docs/jj.md)).

When both sides edit the same function, Yonk still looks closer before it
gives up: edits to different statements merge cleanly even when they sit on
adjacent lines, edits to different tokens or list items of one statement
merge too, and a change that only reindents, reflows or splits a line merges
with a real edit on the other side.

### Lockfiles, manifests and changelogs

Most real conflicts are not in code at all. Yonk merges these files by their
structure instead of by line:

| Files | How |
| --- | --- |
| `package.json`, `package-lock.json`, `pnpm-lock.yaml`, `yarn.lock`, `bun.lock` | key by key, package by package |
| `Cargo.lock`, `uv.lock`, `poetry.lock`, `go.mod`, `go.sum` | keyed blocks and entries |
| `requirements*.txt`, `constraints*.txt`, `.gitignore` | both sides' new lines kept |
| `pom.xml`, `*.csproj`, `*.fsproj`, `*.vbproj`, `Directory.Packages.props` | the dependency lists, as keyed sets |
| `.github/workflows/*.yml`, `action.yml`, `.pre-commit-config.yaml` | action pins and hook revisions |
| `CHANGELOG`, `CHANGES`, `HISTORY`, `NEWS`, other Markdown | entries and sections both sides added |

When both sides bump the same dependency, pin or version to two different
higher versions, Yonk takes the higher one and says so on stderr (`took
higher dependencies.express (^4.18.2 vs ^4.21.0)`). That is a policy, so
`git config merge.yonk.bumps conflict` turns it off. Downgrades and anything
that does not parse as a version stay conflicts. Details:
[`docs/HOW_IT_WORKS.md`](docs/HOW_IT_WORKS.md#2-structured-drivers-for-lockfiles-manifests-and-changelogs).

### Never worse than git

When Yonk is unsure it hands the file back to git's line merge: a version
that fails to parse, a result that no longer parses, a deleted function the
other side changed. A false clean merge is the bug we treat as the worst
possible one. Every fallback is listed in
[`docs/HOW_IT_WORKS.md`](docs/HOW_IT_WORKS.md).

### Catch the breaks git merges silently

A merge can be clean line by line and still break the build: one branch
renames a function while another adds a call to the old name, in a different
file. `yonk check` finds broken references, duplicate definitions and
functions both sides edited, across every file of a merge. In PR mode it
merges the head onto the base in memory, with nothing checked out, and exits
2 on a finding:

```bash
yonk check                                       # the merge in progress, or HEAD
yonk check --base origin/main --head my-branch   # a pull request, merged in memory
```

**On every pull request.** The GitHub Action in [`action/`](action/action.yml)
runs `yonk check` on each PR and posts the findings as annotations;
`strict: true` fails the job instead:

```yaml
on: pull_request
jobs:
  yonk:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0          # the check needs the merge base
      - uses: kaiserarg/yonk/action@main
```

The Action installs Yonk `0.0.1-beta.1` unless you set `version`. `latest`
means the newest stable release and skips pre-releases.

**On every local merge.** Git calls a merge driver once per file, so a break
that spans files still merges. `yonk setup` and `yonk init` therefore install
git hooks that run `yonk check` over the whole merge before it is committed:

- `pre-merge-commit` checks a merge git completed on its own;
- `pre-commit` checks a merge you finish with `git commit` after resolving
  conflicts, and likewise a `git cherry-pick` you finish after conflicts (it
  does nothing on an ordinary commit);
- `post-merge` reports, but cannot block, a merge that arrived without the
  check (a fast-forward, or `--no-verify`);
- `post-rewrite` reports, but cannot block, a break that `git rebase` or
  `git pull --rebase` replayed;
- `post-commit` reports, but cannot block, a break that `git cherry-pick`
  made without conflicts (it does nothing on an ordinary commit).

A break stops the commit with the file, the symbol and the next step, and
leaves the merged result in place to fix. The hooks fail open: if `yonk` is
missing or errors, the commit goes ahead. Existing hooks are kept (a shell
hook gets Yonk's block after its shebang, any other is moved to
`<name>.pre-yonk` and chained), `core.hooksPath` is honoured, and
`yonk setup --uninstall` or `yonk init --undo` removes them byte for byte.
Opt out with `yonk setup --no-merge-check` or `yonk init --no-merge-check`.

### Edit by function

Agents shouldn't have to reproduce a function byte for byte to change it.
Yonk gives them the repo by entity, in a few tokens:

```bash
yonk outline src/cart.ts                     # every entity: kind, name, line range
yonk find discount                           # search entities by name across the repo
yonk show src/cart.ts::Cart.total            # one entity's source
yonk context src/cart.ts::discount           # its source, callers and the tests that reach it
yonk edit replace src/cart.ts::discount      # write by name; re-parses before writing
```

`yonk edit` also does `insert-after`, `insert-before`, `delete` and `rename`,
claims the entity for you, and refuses an edit that would not parse. Every
command takes `--budget <tokens>` and switches to compact agent output when it
detects an agent harness.

### Review by function

`yonk diff` is `git diff` by entity: a list of the functions each file added,
deleted, modified or renamed, then one entity opened on demand, so an agent
(or a reviewer) reads what changed without the whole hunk soup:

```text
$ yonk diff
M cart.ts +6 -2
  ~ fn total +1 -1
  > fn formatMoney <- formatPrice +1 -1
  + fn discount +3
  * between entities +1
$ yonk diff --entity cart.ts::total     # old and new text of one function
```

It takes the same ranges as git (`main...HEAD`, `--staged`) and `--json`.

### Refactor across parallel branches

Renaming a function while nine other agents keep adding calls to it is how
silent breaks happen. `yonk refactor` renames a function or changes its
signature and rewrites every caller in one call:

```bash
yonk refactor rename src/lib.ts::foo bar --commit
yonk refactor signature src/lib.ts::foo --add 0 'ctx: Ctx' ctx --commit
```

With `--commit` it records a `Yonk-Refactor:` trailer, and when another
branch that added new calls to `foo` is merged, Yonk replays the rename onto
those calls too. Nothing is left pointing at the old name.

### Keep agent branches current

```bash
yonk sync                       # fetch and merge main with the Yonk driver, then re-run the checks
yonk restack --stack            # rebase a stack of branches onto a moved main, bottom first; never pushes
yonk land --dry-run             # sync, run the [land] check, push and open the PR via gh
```

### Coordinate before you collide

```bash
yonk claim src/api.ts::handleLogin   # tell other agents what you're editing
yonk who src/api.ts                  # see who else is
yonk radar src/api.ts::handleLogin   # did another worktree or branch already change it?
yonk mcp                             # claim and who as MCP tools
```

Claims carry an intent (`replace`, `extend`, `remove`, `read`), so two agents
that only add code don't block each other. The radar runs as a pre-edit hook
in Claude Code, Codex, Cursor and Grok Build and warns the agent before it
edits a function someone else just changed.

### Drift radar: stop agents rewriting the same helper

Parallel agents love to write the same utility twice, in different files, on
different branches. `yonk dupes` finds functions duplicated across this
worktree and other agents' worktrees and branches, and `--check` exits 2 so it
can gate CI. As a pre-edit hook (`--from-hook`) it warns an agent that's about
to add a function that already exists.

```bash
yonk dupes                                  # duplicates across worktrees and branches
yonk dupes --similar-to src/util.ts::slugify
```

### Run only the tests that matter

`yonk verify` maps a diff against a base ref to the tests it affects, and runs
only those; `yonk verify --json` hands the selection to a harness, and
`yonk daemon` keeps the map warm.

Before you let it skip anything, read
[Run only the affected tests](docs/guides/affected-tests.md).

### Explain any merge

`yonk explain <merge>` shows which side won in each function, `yonk blame
path::fn` lists the commits that changed one function across renames,
`yonk log --entities` shows what each commit changed by function, and
`yonk preview <branch>` dry-runs a merge in memory.

### Show what Yonk saved

The merge driver keeps local totals in `.git/yonk/stats.jsonl` (never sent
anywhere; set `YONK_STATS=0` to turn it off). `yonk stats` prints them, and
`yonk stats --badge` prints a badge for your own README:

```bash
yonk stats --badge
```

```markdown
[![yonk: 42 conflicts avoided](https://img.shields.io/badge/yonk-42%20conflicts%20avoided-brightgreen)](https://github.com/kaiserarg/yonk)
```

`yonk stats --card` draws the same totals as a shareable 1200x630 SVG card
("42 merge conflicts avoided this week"), built from the local stats only;
nothing is uploaded. `--period month` or `--period all` widens it:

```bash
yonk stats --card -o yonk-card.svg
yonk stats --card --period month -o yonk-card.svg
```

## Works with your agents

Yonk ships ready-made integrations for the agents you already run.
`yonk init --agent` detects Claude Code, Codex, Cursor, OpenCode, Grok Build and
Gemini CLI from their config files and installs everything for each in one command:

| Harness | What Yonk installs |
| --- | --- |
| Claude Code | Skill, radar pre-edit hook, MCP server (or the bundled plugin) |
| Codex | `AGENTS.md` snippet, pre-edit hook, MCP command |
| Cursor | Project rule, MCP config, pre-edit hook |
| OpenCode | Instructions file and `opencode.json` |
| Grok Build | Pre-edit hook |
| Gemini CLI | `GEMINI.md` snippet, radar pre-edit hook, MCP server, session-start brief (opt-in: `--orient-hook`) |
| Any agent that reads `AGENTS.md` | Generic snippet |
| Conductor, OpenHands, Claude Squad, Vibe Kanban | Worktree setup hook |

Details, and how to install each by hand:
[`integrations/README.md`](integrations/README.md). There is also a
[VS Code extension](integrations/vscode) that shows claims and radar
warnings in the editor.

## How it works

1. Git calls `yonk merge` for each file with base, ours and theirs.
2. Yonk parses each version once and splits it into entities: functions,
   classes, methods, top-level declarations.
3. It matches entities across the three versions, including renames and
   moves, and merges each one: taken from one side, both added, or
   line-merged inside the entity when both sides edited it.
4. It validates the result (it must parse, no top-level line lost or
   doubled) and falls back to git's line merge on any doubt.
5. `yonk check` then looks across files for references the merge broke.

The full walkthrough, with diagrams: [`docs/HOW_IT_WORKS.md`](docs/HOW_IT_WORKS.md).
Embedding the engine in your own tool: [`docs/EMBEDDING.md`](docs/EMBEDDING.md).

## FAQ

**Can't the agent just resolve the conflict?**
It can, at the cost of another run, more wall time, more tokens, and a
resolution that may drop the other side's change. Yonk removes the false
conflicts before any agent sees them and leaves real ones alone.

**Which languages?**
TypeScript, TSX, JavaScript, Python, Go, Java and Rust are merged entity by
entity. Every other file gets git's normal line merge, so nothing gets worse.
Adding a language is one [language pack](docs/LANGUAGE_PACKS.md).

**What if a merge is wrong?**
When Yonk is unsure, it leaves git's conflict for you. The wrong merges found in
our benchmarks are in [`docs/BENCHMARK.md`](docs/BENCHMARK.md) with their status,
and the fixed ones are regression tests. If you find one, run `yonk report`: it
bundles the three versions, redacted, for an issue.

**Does it send anything anywhere?**
No. Yonk makes no network calls at runtime and has no telemetry. Stats stay in
`.git/yonk/`.

**How is it different from other semantic merge tools?**
Yonk is built for agents: entity-level editing, claims, refactors that replay
at merge, cross-file checks and agent integrations, not only a merge driver.
A sourced comparison: [`docs/COMPARISON.md`](docs/COMPARISON.md).

**Does it work with rebase, cherry-pick and jj?**
Yes, each flow has an end-to-end test: [`docs/WORKFLOWS.md`](docs/WORKFLOWS.md),
[`docs/jj.md`](docs/jj.md).

## Roadmap

Merge is why people try Yonk; the function-level layer is why they keep it.
Next up: a merge queue that batches non-overlapping PRs (`yonk queue`, in
preview), affected-test runs at merge time, per-branch environments, and one
agent-driven pipeline. See [`CHANGELOG.md`](CHANGELOG.md) for what has landed.

## Contributing

Issues and pull requests are welcome. Start with
[`CONTRIBUTING.md`](CONTRIBUTING.md), which has the one command that runs the
same checks as CI. Read [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) before
changing the merge engine.

- [`CHANGELOG.md`](CHANGELOG.md): what changed in each release.
- [`SECURITY.md`](SECURITY.md): how to report a vulnerability privately.
- [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md): the Contributor Covenant we
  follow.

## License

[Apache-2.0](LICENSE)
