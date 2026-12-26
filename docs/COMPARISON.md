# How Yonk compares

The first question about Yonk is usually "how is this different from weave,
Mergiraf or Aura?". This page answers it with facts, and each row of the
tables links to where the fact comes from. Facts about other tools come from
their own public docs, or for Aura also its source code, as of December 2026.
Those projects move fast, so check the linked source before relying on a cell.
If a cell is wrong, open a PR that fixes it and include the link.

"None documented" means we found no such feature in the tool's public docs. It
does not mean the feature can never exist.

## The tools

- **Git's line merge** (`git merge` with its default 3-way text merge) is the
  baseline every other tool falls back to.
- **[git rerere](https://git-scm.com/docs/git-rerere)** ("reuse recorded
  resolution") records how you resolved a conflict and replays that
  resolution when the same conflict comes back. It does not merge anything
  new by itself.
- **[weave](https://github.com/Ataraxy-Labs/weave)** (Ataraxy Labs) is an
  entity-level merge driver built on tree-sitter, with an MCP server and
  agent tools.
- **[Mergiraf](https://mergiraf.org/)** is a syntax-aware Git merge driver
  built on tree-sitter. It merges syntax trees and keeps conflict markers when
  a case looks suspicious.
- **[Gitslice](https://gitslice.io/)** is a different kind of tool: a
  Git-compatible source-control server for teams and coding agents. Merges
  and rebases run on its server. It is not a merge driver.
- **[Aura](https://github.com/naridon-inc/aura)** (Naridon) records which agent
  changed each function and why, and signs that record. It is a layer on top
  of Git, not a replacement for it ([README](https://github.com/naridon-inc/aura/blob/master/README.md)). It includes a
  function-level merge driver, claims, an MCP server and a desktop app.
- **Yonk** is a Git merge driver that merges code entity by entity (function
  by function) for parallel AI agents. It adds structured lockfile merges, a
  claim board and agent integrations. See [ARCHITECTURE.md](ARCHITECTURE.md).

## Feature table

| Feature | Git (line merge) | git rerere | weave | Mergiraf | Gitslice | Aura | Yonk |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Languages | Language-agnostic: merges lines of text ([git-merge-file](https://git-scm.com/docs/git-merge-file)) | Language-agnostic: replays recorded text resolutions ([git-rerere](https://git-scm.com/docs/git-rerere)) | More than 30 programming languages plus JSON, YAML, TOML, XML, CSV and Markdown; other files fall back to Git's line merge ([README](https://github.com/Ataraxy-Labs/weave)) | 30 programming languages plus formats such as JSON, YAML, TOML, HTML, XML, `go.mod` and `go.sum` ([supported languages](https://mergiraf.org/languages.html)) | Language-agnostic: text merges on the server ([site](https://gitslice.io/)) | Parses 13 languages, including Rust, Java, C# and C++, for its history and review ([README](https://github.com/naridon-inc/aura/blob/master/README.md)). Its Git merge driver is narrower: `--install` routes Rust, TypeScript, TSX, Python and Go files to it, and others keep Git's line merge ([merge_driver.rs](https://github.com/naridon-inc/aura/blob/2543028a890be859c561774d5d0d58d7f44a7d66/src/merge_driver.rs)) | TypeScript, TSX, JavaScript, Python, Go, Java and Rust; other files get a line merge, apart from the lockfiles, config and changelogs below ([parse/mod.rs](../crates/yonk-core/src/parse/mod.rs), [LANGUAGE_PACKS.md](LANGUAGE_PACKS.md)) |
| Protection against a false clean merge | None beyond the text merge: changes on different lines merge cleanly even if they break the code ([git-merge-file](https://git-scm.com/docs/git-merge-file)) | Replays a resolution only for a conflict it has seen before, and you can turn it off ([git-rerere](https://git-scm.com/docs/git-rerere)) | Conflicts on divergent concurrent additions and on two different decorators on one function; `weave land` labels each file proven, verified or refused ([README](https://github.com/Ataraxy-Labs/weave)) | Returns Git's line merge when that merge is clean, and otherwise keeps conflict markers in suspicious cases; `mergiraf review` lets you inspect a merge it solved ([mergiraf.org](https://mergiraf.org/)) | Changes that touch the same paths are restacked and checked again; required checks run before a change lands ([blog](https://gitslice.io/blogs/agent-scale-source-control)) | Falls back to `git merge-file`, and says so on stderr, when a version has a syntax error or the driver is in doubt ([merge_driver.rs](https://github.com/naridon-inc/aura/blob/2543028a890be859c561774d5d0d58d7f44a7d66/src/merge_driver.rs)). Different new functions added at the same spot are both kept, and a function both sides edited gets a line merge of its body; we found no re-parse of the merged result in the source ([merge_driver_engine.rs](https://github.com/naridon-inc/aura/blob/2543028a890be859c561774d5d0d58d7f44a7d66/src/merge_driver_engine.rs)) | Falls back to the whole-file line merge if any version fails to parse, if the merged result no longer parses, or if a top-level line is lost or doubled. When no entity moved and the line merge is clean, the output is byte-identical to `git merge-file` ([merge.rs](../crates/yonk-core/src/merge.rs)) |
| Semantic checks after a merge | None ([git-merge](https://git-scm.com/docs/git-merge)) | None ([git-rerere](https://git-scm.com/docs/git-rerere)) | `weave check` looks for lost lines, duplicates, leftover markers and dangling names. The README says this does not establish cross-file or runtime correctness ([README](https://github.com/Ataraxy-Labs/weave)) | None documented ([mergiraf.org](https://mergiraf.org/)) | Required checks and `merge.yaml` recheck rules run on the server ([site](https://gitslice.io/)) | None documented on the merged result. Checks run at other times: a pre-commit hook compares the stated intent with the AST changes, and `aura pr-review` reports layer violations and affected callers ([README](https://github.com/naridon-inc/aura/blob/master/README.md), [guide](https://github.com/naridon-inc/aura/blob/master/docs/guide.md)). A Claude Code hook names callers that an edit left behind ([checks/hook.rs](https://github.com/naridon-inc/aura/blob/2543028a890be859c561774d5d0d58d7f44a7d66/src/checks/hook.rs)) | Checks for broken references, duplicate definitions, changed argument counts, struct literals missing a field, and functions both sides edited, including a cross-file pass ([checks/mod.rs](../crates/yonk-core/src/checks/mod.rs)). The `yonk merge` driver runs them on Git's clean line merge before it takes that over its own conflict, and keeps the conflict when they flag a break ([merge.rs](../crates/yonk-core/src/merge.rs)). When it keeps Git's clean result although a break was counted (one side deleted a definition the other side's new code still reads), it prints each finding on stderr ([merge_cmd.rs](../crates/yonk/src/merge_cmd.rs)). `yonk setup` and `yonk init` install `pre-merge-commit`, `pre-commit` and `post-merge` hooks that run `yonk check` over the whole merge, print each finding, and stop the merge commit on a break ([setup.rs](../crates/yonk/src/setup.rs), [merge_check_hooks.rs](../crates/yonk/tests/merge_check_hooks.rs)) |
| Lockfile and config merging | Text merge. The `union` driver can be set per path in `.gitattributes` ([gitattributes](https://git-scm.com/docs/gitattributes#_built_in_merge_drivers)) | Replays past resolutions only ([git-rerere](https://git-scm.com/docs/git-rerere)) | Entity-level merges for JSON keys, YAML, TOML, XML, CSV and INI; lockfiles are not named ([README](https://github.com/Ataraxy-Labs/weave)) | Structured merges for JSON, YAML, TOML, `go.sum` and `requirements.txt`; other lockfiles are not named ([supported languages](https://mergiraf.org/languages.html)) | A `merge.yaml` rule can regenerate a lockfile (for example `package-lock.json`) in CI and recheck it when the base changes ([site](https://gitslice.io/)) | Key-level merges for JSON, YAML, TOML and `.env` in the `aura-merge` crate, which skips lockfiles ([aura-merge](https://github.com/naridon-inc/aura/blob/master/crates/aura-merge/README.md)). The Git driver's installed patterns cover code files only ([merge_driver.rs](https://github.com/naridon-inc/aura/blob/2543028a890be859c561774d5d0d58d7f44a7d66/src/merge_driver.rs)) | Key-wise merges for `package.json` and `package-lock.json`, block merges for `Cargo.lock`, `uv.lock`, `poetry.lock` and `yarn.lock`, a set merge for `go.sum` and a union merge for changelogs. A file it cannot reproduce byte for byte goes to the line merge ([structured/mod.rs](../crates/yonk-core/src/structured/mod.rs)) |
| Agent hooks and MCP | None ([git-merge](https://git-scm.com/docs/git-merge)) | None ([git-rerere](https://git-scm.com/docs/git-rerere)) | An MCP server (`weave-mcp`) with one tool per command ([README](https://github.com/Ataraxy-Labs/weave)) | None documented ([mergiraf.org](https://mergiraf.org/)) | Agents work through the `gs` CLI or a stdio MCP server ([site](https://gitslice.io/)) | An MCP server with more than 30 tools, Git hooks, and session tracking for Claude Code, Gemini CLI, Codex CLI, Kimi, Cursor and OpenCode ([README](https://github.com/naridon-inc/aura/blob/master/README.md)) | An MCP server (`yonk mcp`), a Claude Code pre-edit hook, and setup files for Codex, Cursor, opencode and `AGENTS.md` ([mcp.md](mcp.md), [integrations](../integrations/README.md)) |
| Claims (who is editing what) | None ([git-merge](https://git-scm.com/docs/git-merge)) | None ([git-rerere](https://git-scm.com/docs/git-rerere)) | Advisory entity claims through a CRDT layer. The MCP tools for them only appear with `WEAVE_EXPERIMENTAL=1` ([README](https://github.com/Ataraxy-Labs/weave)) | None documented ([mergiraf.org](https://mergiraf.org/)) | Agents reserve paths with advisory intents ([site](https://gitslice.io/)) | Function claims with collision warnings, and file zones in `warn` or `block` mode ([aura-zones](https://github.com/naridon-inc/aura/blob/master/crates/aura-zones/README.md)). Zones can be shared with a team through Aura's cloud ([team_zones](https://github.com/naridon-inc/aura/blob/2543028a890be859c561774d5d0d58d7f44a7d66/src/team_zones/mod.rs)); live team awareness is part of the paid Team plan ([pricing](https://auravcs.com/pricing)) | `yonk claim` and `yonk who` for files or functions, with expiry. The board is shared by all worktrees, and machines can sync it through a Git ref ([claims.rs](../crates/yonk-core/src/claims.rs), [mcp.md](mcp.md)) |
| License | GPL-2.0 ([git-scm.com](https://git-scm.com/about/free-and-open-source)) | GPL-2.0, as part of Git ([git-scm.com](https://git-scm.com/about/free-and-open-source)) | MIT or Apache-2.0 ([README](https://github.com/Ataraxy-Labs/weave)) | GPL-3.0 ([README on docs.rs](https://docs.rs/crate/mergiraf/latest/source/README.md)) | Apache-2.0 ([blog](https://gitslice.io/blogs/agent-scale-source-control)) | Apache-2.0 for the engine, CLI, desktop app and VS Code extension ([LICENSE](https://github.com/naridon-inc/aura/blob/master/LICENSE), [FAQ](https://auravcs.com/faq)) | Apache-2.0 ([Cargo.toml](../Cargo.toml)) |
| Local or hosted | Local ([git-merge](https://git-scm.com/docs/git-merge)) | Local ([git-rerere](https://git-scm.com/docs/git-rerere)) | Local CLI and MCP server, plus an optional hosted service that comments on GitHub PRs (`weave-github`) ([README](https://github.com/Ataraxy-Labs/weave)) | Local ([mergiraf.org](https://mergiraf.org/)) | Hosted at gitslice.io, with a local `gs` CLI; the site says it can be self-hosted ([site](https://gitslice.io/)) | Local, on top of Git, with your remotes unchanged. Cloud sync is optional, and telemetry is on unless you opt out ([README](https://github.com/naridon-inc/aura/blob/master/README.md)). Paid plans add team sync and cloud machines ([pricing](https://auravcs.com/pricing)) | Local. No network access at runtime, except `--sync` for claims, which pushes to and fetches from your own Git remote ([README](../README.md), [mcp.md](mcp.md)) |

## Aura

Aura and Yonk overlap on function-level merging, claims and MCP, but they
start from different problems. Aura's is provenance: what an agent changed,
why, and whether that matches what it said it would do
([README](https://github.com/naridon-inc/aura/blob/master/README.md)). Yonk's is the merge itself.

You do not have to leave Git to use Aura. Its README says your history,
remotes and workflow stay as they are ([README](https://github.com/naridon-inc/aura/blob/master/README.md)).

Where Aura is ahead:

- **Provenance**: signed, per-function records of who or what made a change
  and why ([README](https://github.com/naridon-inc/aura/blob/master/README.md)).
  Yonk has no signed record of which agent made a change or why. It can record
  which side won in each function of a merge
  ([provenance.rs](../crates/yonk-core/src/provenance.rs)), and `yonk blame`
  lists the commits that changed a function
  ([blame.rs](../crates/yonk/src/blame.rs)).
- **Languages for history and review**: Aura parses 13, including C# and C++,
  which Yonk does not parse ([README](https://github.com/naridon-inc/aura/blob/master/README.md),
  [LANGUAGE_PACKS.md](LANGUAGE_PACKS.md)). This lead does not extend to its Git
  merge driver, whose installed patterns cover fewer languages than Yonk
  merges (see the table).
- **Undo**: `aura rewind` reverts one function without reverting the commit
  around it ([guide](https://github.com/naridon-inc/aura/blob/master/docs/guide.md)).
- **Workspace**: a desktop app, a VS Code extension and a task runner that
  works through a backlog with several agents ([README](https://github.com/naridon-inc/aura/blob/master/README.md)).

Where Yonk is different:

- **Checks on the merge**: Yonk checks the merged code for broken references
  and other breaks, and its hooks can stop the merge commit
  ([setup.rs](../crates/yonk/src/setup.rs)). We found no documented Aura check
  that runs on the merged result.
- **Lockfiles**: Yonk merges them
  ([structured/mod.rs](../crates/yonk-core/src/structured/mod.rs)). Aura's merge
  crate skips them ([aura-merge](https://github.com/naridon-inc/aura/blob/master/crates/aura-merge/README.md)).
- **Setup**: `yonk setup` turns the merge driver on
  ([setup.rs](../crates/yonk/src/setup.rs)). Aura's is turned on with
  `aura merge-driver --install` ([merge_driver.rs](https://github.com/naridon-inc/aura/blob/2543028a890be859c561774d5d0d58d7f44a7d66/src/merge_driver.rs)), or by
  its task runner before it merges parallel work back
  ([aura_loop_run.rs](https://github.com/naridon-inc/aura/blob/2543028a890be859c561774d5d0d58d7f44a7d66/src/aura_loop_run.rs)).

We have not run Aura on the benchmark merges below, so this page makes no claim
about which of the two merges more conflicts. Links to Aura's source code are
pinned to the commit we read.

## Cursor Origin

[Origin](https://cursor.com/docs/origin) is a hosted Git forge: it stores
repositories and runs pull requests, as GitHub does. Yonk is a merge driver
that runs on your machine. They do different jobs, so Origin is not a column
in the table. Origin is in early beta on paid plans
([docs](https://cursor.com/docs/origin)). Cursor's documentation now uses the
name Grok Build, and the links here redirect to it.

- **Merging**: Origin shows a pull request's merge conflicts so that you can
  resolve them before merging
  ([pull requests](https://cursor.com/docs/origin/pull-requests)). When a stack
  of pull requests is rebased on the server and hits a conflict, Origin moves
  nothing and asks you to resolve it locally
  ([stacks](https://cursor.com/docs/origin/cli/reference/stacks)). Function-level
  merging is not documented.
- **Checks**: Origin CI runs your jobs on the merge of a pull request into its
  base branch ([Origin CI](https://cursor.com/docs/origin/ci)). A test run there
  can catch breaks that Yonk's static checks cannot.
- **Claims**: not documented
  ([agents](https://cursor.com/docs/origin/agents)).
- **Where Origin is ahead**: hosting, code review, CI, GitHub mirroring and
  cloud agents in one place ([docs](https://cursor.com/docs/origin)). Yonk has
  no hosted service.

Origin works with standard Git, including from Claude Code and Codex
([docs](https://cursor.com/docs/origin)). Yonk can therefore handle the merges
and rebases you run in a local clone of an Origin repository. It does not
change merges that Origin runs on its server.

## Benchmark

These numbers come from two sections of BENCHMARK.md: the human merges
from the [2026-12-14 head-to-head](BENCHMARK.md#2026-12-14-git-yonk-weave-and-mergiraf-head-to-head-bead-yonk-slg73), and the agent PRs
from the [2026-12-25 run](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn) of all 19 repos on one newer Yonk commit, where only the conflicted files were merged again.
Each replays its merges once with plain Git and once with each of
Yonk, weave 0.7.1 and Mergiraf 0.20.0 as the merge driver
(`yonk bench --driver`). Conflicts are
counted in files, in every language, including files a tool cannot parse.
"Removed" means Git left the file conflicted and the tool merged it cleanly;
"added" means Git merged the file cleanly and the tool conflicted on it.
Git rerere, Gitslice and Aura are not in the table: rerere only replays
resolutions recorded earlier, Gitslice is a server, not a merge driver, and
Aura has not been run on these merges.

| Benchmark | Git (line merge) | weave | Mergiraf | Yonk |
| --- | --- | --- | --- | --- |
| Human merges: newest 100 merges of 20 pinned repos (1,989 merges), conflicted files removed ([BENCHMARK.md](BENCHMARK.md#2026-12-14-git-yonk-weave-and-mergiraf-head-to-head-bead-yonk-slg73)) | 598 conflicted files, the baseline ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 60 removed (10.0%), 13 added ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 103 removed (17.2%), 4 added ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 223 removed (37.3%), 0 added ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) |
| Code files only, same run | 277 conflicted files ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 39 removed ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | **70 removed**: Mergiraf merges more code than Yonk ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)) | 40 removed ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) |
| Config (mostly `package.json`) and changelogs, same run | 170 config and 88 changelog files conflicted ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 3 config, 2 changelogs ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 10 config, 3 changelogs ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 83 config, 82 changelogs; most of Yonk's lead, mostly in express ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)) |
| False clean merges among the conflicts each tool removed (human merges, then agent PRs) | Not applicable: Git left these files conflicted ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 0 and 4 of the 122 agent-PR results read ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each), [agent PRs](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)) | 5 and 18 of the 153 agent-PR results read: mostly a name declared or imported twice, or a use of a name the other side removed ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each), [agent PRs](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)) | 0 and 2, with all 166 agent-PR results read and 2 unsure. The 2 are vscode `613fe2ad5a63`, where the result calls a method the other side deleted in another file, and litellm `ad95a9a7cd0a`, where one class gets the same field from both sides with different types. The merge driver should have kept both conflicts ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each), [agent PRs](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)). An earlier run (1,500 merges of 5 repos) found 2 among the 7 conflicts Yonk removed then; both are fixed on main ([BENCHMARK.md](BENCHMARK.md#2026-12-12-five-repos-after-never-worse-than-git-bead-yonk-9h9), [yonk check](BENCHMARK.md#2026-12-12-does-yonk-check-flag-the-two-false-clean-merges-bead-yonk-fk44)) |
| Removed conflicts whose clean result differs from the human merge commit, same run | Baseline ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 17 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 33 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 88: 14 order only, 42 where the human also edited, 32 content; 72 of the 88 are express. Not hand-triaged in this run ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) |
| Agent PRs: 1,354 entries (merges and pairs of open PRs) of 19 repos ([agent PRs](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)) | 493 conflicted files ([agent PRs](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)) | 131 removed (26.5%) ([agent PRs](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)) | **178 removed (36.1%)** ([agent PRs](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)) | 166 removed (33.6%), second of the three ([agent PRs](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)) |
| Time for the 1,989 human merges, seconds ([BENCHMARK.md](BENCHMARK.md#2026-12-14-git-yonk-weave-and-mergiraf-head-to-head-bead-yonk-slg73)) | Every run replays Git too, so it has no separate time ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 594 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 675 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 576. A wash: the replay, not the driver, dominates ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)) |

Where Yonk loses ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)):

- **Code files**: Mergiraf removes 70 of the 277 code conflicts, Yonk 40
  and weave 39. Without express, Mergiraf removes 70 to Yonk's 62. Mergiraf
  merges inside a function at the syntax-tree level; Yonk leaves a function
  both sides edited conflicted. Mergiraf pays for it with 5 confirmed false
  clean merges where Yonk has none
  ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)).
- **Agent PRs**: Mergiraf removes more conflicts than Yonk. Of the 493 conflicted files, Mergiraf removes
  178, weave 131 and Yonk 166
  ([BENCHMARK.md](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)).
  Mergiraf merges two edits inside one function more often. Mergiraf has 18 false clean
  merges among the 153 results read, weave 4 among 122 and Yonk 2 among 166; every file
  Yonk removed was read, and only part of the results of weave and Mergiraf.
- **Two known wrong merges on agent PRs**: in vscode `613fe2ad5a63`, one side deleted a
  method and the other added a call to it in another file, `agentService.ts`; the result
  does not compile. Mergiraf makes the same wrong merge. In litellm `ad95a9a7cd0a`, both
  sides gave one class in `vertex_ai.py` a `media_resolution` field with different
  types, and a type checker rejects the result. weave makes the same wrong merge. In
  both, Yonk should have kept the conflict
  ([BENCHMARK.md](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)).
- **Agent PRs, the full bench**: the numbers above count the files git leaves
  conflicted. The full bench, which also shows conflicts a tool adds over git, covers 7
  of the corpus's 19 repos on this commit. The missing ones are BerriAI/litellm,
  airbytehq/airbyte, calcom/cal.com, getsentry/sentry, grafana/grafana,
  home-assistant/core, microsoft/typescript-go, microsoft/vscode, mlflow/mlflow,
  supabase/supabase, temporalio/temporal, vercel/next.js, all for lack of time
  ([BENCHMARK.md](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)).
  The older runs of 17 repos had Yonk add 6, weave 44 and Mergiraf 2
  ([BENCHMARK.md](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-the-agent-pr-repos-left-out-bead-yonk-rk03r)).
- Yonk's lead in total removed files comes from `package.json` and
  changelogs, mostly in one repo (express), not from code.

weave publishes its own benchmark against Git and Mergiraf in its
[README](https://github.com/Ataraxy-Labs/weave). Those numbers are weave's own,
and we have not reproduced them.

## Which one should I use?

- **Conflicts across many languages**: Mergiraf and weave both parse far
  more languages than Yonk does today. For a language Yonk does not parse,
  it gives the same result as Git's line merge. On code files in the
  head-to-head run, Mergiraf also merged more conflicts than Yonk (70 to
  40), at the cost of 5 false clean merges
  ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)).
- **Repeated rebases of the same branch**: turn on `git rerere`. It works
  alongside any merge driver, Yonk included.
- **Many agents working in one repository at once**: Yonk and weave both target
  this case. Yonk's priority is avoiding false clean merges: when in doubt,
  it falls back to the line merge. That is a goal, not a guarantee. Our own
  benchmark found 2 false clean merges among the 7 conflicts Yonk removed in
  1,500 real merges: an in-file rename next to new callers of the old name
  (express) and a cross-file break (prometheus)
  ([BENCHMARK.md](BENCHMARK.md#2026-12-12-five-repos-after-never-worse-than-git-bead-yonk-9h9)).
  Both are fixed on main: the merge driver conflicts on the express file,
  and `yonk check` flags the prometheus break
  ([BENCHMARK.md](BENCHMARK.md#2026-12-12-does-yonk-check-flag-the-two-false-clean-merges-bead-yonk-fk44)).
  In the later run on 1,989 human merges, Yonk had no confirmed false clean
  merge and Mergiraf had 5
  ([BENCHMARK.md](BENCHMARK.md#2026-12-14-git-yonk-weave-and-mergiraf-head-to-head-bead-yonk-slg73)).
  On the agent PRs of 19 repos, Yonk had 2 among 166 removed conflicts (vscode
  `613fe2ad5a63` and litellm `ad95a9a7cd0a`), weave 4 among the 122 read and Mergiraf 18
  among the 153 read. Mergiraf removed the most conflicts: 178 to Yonk's 166 and weave's
  131
  ([BENCHMARK.md](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn)).
  `yonk setup` installs git hooks that run `yonk check` on every merge
  before it is committed; keep them on rather than trusting a clean result
  alone.
  Yonk also merges lockfiles and coordinates agents through claims, and it
  runs only on your machine.
- **A hosted source-control server built for agents**: Gitslice replaces the
  server side of your workflow rather than the merge driver.
- **A signed record of what each agent changed and why**: Aura is built for
  this, and Yonk does not do it ([README](https://github.com/naridon-inc/aura/blob/master/README.md)).
- **A hosted forge with pull requests and CI**: Cursor Origin is one
  ([docs](https://cursor.com/docs/origin)). Yonk can run in your local clone of
  its repositories.
