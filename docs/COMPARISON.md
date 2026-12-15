# How Yonk compares

The first question about Yonk is usually "how is this different from weave or
Mergiraf?". This page answers it with facts, and each row of the tables links
to where the fact comes from. Facts about other tools come from their own
public docs as of December 2026. Those projects move fast, so check the linked
source before relying on a cell. If a cell is wrong, open a PR that fixes it
and include the link.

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
- **Yonk** is a Git merge driver that merges code entity by entity (function
  by function) for parallel AI agents. It adds structured lockfile merges, a
  claim board and agent integrations. See [ARCHITECTURE.md](ARCHITECTURE.md).

## Feature table

| Feature | Git (line merge) | git rerere | weave | Mergiraf | Gitslice | Yonk |
| --- | --- | --- | --- | --- | --- | --- |
| Languages | Language-agnostic: merges lines of text ([git-merge-file](https://git-scm.com/docs/git-merge-file)) | Language-agnostic: replays recorded text resolutions ([git-rerere](https://git-scm.com/docs/git-rerere)) | More than 30 programming languages plus JSON, YAML, TOML, XML, CSV and Markdown; other files fall back to Git's line merge ([README](https://github.com/Ataraxy-Labs/weave)) | 30 programming languages plus formats such as JSON, YAML, TOML, HTML, XML, `go.mod` and `go.sum` ([supported languages](https://mergiraf.org/languages.html)) | Language-agnostic: text merges on the server ([site](https://gitslice.io/)) | TypeScript, TSX, JavaScript, Python and Go; all other files get a line merge ([language.rs](../crates/yonk-core/src/language.rs), [ARCHITECTURE.md](ARCHITECTURE.md)) |
| Protection against a false clean merge | None beyond the text merge: changes on different lines merge cleanly even if they break the code ([git-merge-file](https://git-scm.com/docs/git-merge-file)) | Replays a resolution only for a conflict it has seen before, and you can turn it off ([git-rerere](https://git-scm.com/docs/git-rerere)) | Conflicts on divergent concurrent additions and on two different decorators on one function; `weave land` labels each file proven, verified or refused ([README](https://github.com/Ataraxy-Labs/weave)) | Returns Git's line merge when that merge is clean, and otherwise keeps conflict markers in suspicious cases; `mergiraf review` lets you inspect a merge it solved ([mergiraf.org](https://mergiraf.org/)) | Changes that touch the same paths are restacked and checked again; required checks run before a change lands ([blog](https://gitslice.io/blogs/agent-scale-source-control)) | Falls back to the whole-file line merge if any version fails to parse, if the merged result no longer parses, or if a top-level line is lost or doubled. When no entity moved and the line merge is clean, the output is byte-identical to `git merge-file` ([merge.rs](../crates/yonk-core/src/merge.rs)) |
| Semantic checks after a merge | None ([git-merge](https://git-scm.com/docs/git-merge)) | None ([git-rerere](https://git-scm.com/docs/git-rerere)) | `weave check` looks for lost lines, duplicates, leftover markers and dangling names. The README says this does not establish cross-file or runtime correctness ([README](https://github.com/Ataraxy-Labs/weave)) | None documented ([mergiraf.org](https://mergiraf.org/)) | Required checks and `merge.yaml` recheck rules run on the server ([site](https://gitslice.io/)) | Checks for broken references, duplicate definitions, changed argument counts, struct literals missing a field, and functions both sides edited, including a cross-file pass ([checks/mod.rs](../crates/yonk-core/src/checks/mod.rs)). The `yonk merge` driver runs them on Git's clean line merge before it takes that over its own conflict, and keeps the conflict when they flag a break ([merge.rs](../crates/yonk-core/src/merge.rs)). When it keeps Git's clean result although a break was counted (one side deleted a definition the other side's new code still reads), it prints each finding on stderr ([merge_cmd.rs](../crates/yonk/src/merge_cmd.rs)). `yonk setup` and `yonk init` install `pre-merge-commit`, `pre-commit` and `post-merge` hooks that run `yonk check` over the whole merge, print each finding, and stop the merge commit on a break ([setup.rs](../crates/yonk/src/setup.rs), [merge_check_hooks.rs](../crates/yonk/tests/merge_check_hooks.rs)) |
| Lockfile and config merging | Text merge. The `union` driver can be set per path in `.gitattributes` ([gitattributes](https://git-scm.com/docs/gitattributes#_built_in_merge_drivers)) | Replays past resolutions only ([git-rerere](https://git-scm.com/docs/git-rerere)) | Entity-level merges for JSON keys, YAML, TOML, XML, CSV and INI; lockfiles are not named ([README](https://github.com/Ataraxy-Labs/weave)) | Structured merges for JSON, YAML, TOML, `go.sum` and `requirements.txt`; other lockfiles are not named ([supported languages](https://mergiraf.org/languages.html)) | A `merge.yaml` rule can regenerate a lockfile (for example `package-lock.json`) in CI and recheck it when the base changes ([site](https://gitslice.io/)) | Key-wise merges for `package.json` and `package-lock.json`, block merges for `Cargo.lock`, `uv.lock`, `poetry.lock` and `yarn.lock`, a set merge for `go.sum` and a union merge for changelogs. A file it cannot reproduce byte for byte goes to the line merge ([structured/mod.rs](../crates/yonk-core/src/structured/mod.rs)) |
| Agent hooks and MCP | None ([git-merge](https://git-scm.com/docs/git-merge)) | None ([git-rerere](https://git-scm.com/docs/git-rerere)) | An MCP server (`weave-mcp`) with one tool per command ([README](https://github.com/Ataraxy-Labs/weave)) | None documented ([mergiraf.org](https://mergiraf.org/)) | Agents work through the `gs` CLI or a stdio MCP server ([site](https://gitslice.io/)) | An MCP server (`yonk mcp`), a Claude Code pre-edit hook, and setup files for Codex, Cursor, opencode and `AGENTS.md` ([mcp.md](mcp.md), [integrations](../integrations/README.md)) |
| Claims (who is editing what) | None ([git-merge](https://git-scm.com/docs/git-merge)) | None ([git-rerere](https://git-scm.com/docs/git-rerere)) | Advisory entity claims through a CRDT layer. The MCP tools for them only appear with `WEAVE_EXPERIMENTAL=1` ([README](https://github.com/Ataraxy-Labs/weave)) | None documented ([mergiraf.org](https://mergiraf.org/)) | Agents reserve paths with advisory intents ([site](https://gitslice.io/)) | `yonk claim` and `yonk who` for files or functions, with expiry. The board is shared by all worktrees, and machines can sync it through a Git ref ([claims.rs](../crates/yonk-core/src/claims.rs), [mcp.md](mcp.md)) |
| License | GPL-2.0 ([git-scm.com](https://git-scm.com/about/free-and-open-source)) | GPL-2.0, as part of Git ([git-scm.com](https://git-scm.com/about/free-and-open-source)) | MIT or Apache-2.0 ([README](https://github.com/Ataraxy-Labs/weave)) | GPL-3.0 ([README on docs.rs](https://docs.rs/crate/mergiraf/latest/source/README.md)) | Apache-2.0 ([blog](https://gitslice.io/blogs/agent-scale-source-control)) | Apache-2.0 ([Cargo.toml](../Cargo.toml)) |
| Local or hosted | Local ([git-merge](https://git-scm.com/docs/git-merge)) | Local ([git-rerere](https://git-scm.com/docs/git-rerere)) | Local CLI and MCP server, plus an optional hosted service that comments on GitHub PRs (`weave-github`) ([README](https://github.com/Ataraxy-Labs/weave)) | Local ([mergiraf.org](https://mergiraf.org/)) | Hosted at gitslice.io, with a local `gs` CLI; the site says it can be self-hosted ([site](https://gitslice.io/)) | Local. No network access at runtime, except `--sync` for claims, which pushes to and fetches from your own Git remote ([README](../README.md), [mcp.md](mcp.md)) |

## Benchmark

These numbers come from one head-to-head run recorded in
[BENCHMARK.md](BENCHMARK.md#2026-12-14-git-yonk-weave-and-mergiraf-head-to-head-bead-yonk-slg73): the same past merges, replayed once
with plain Git and once with each of Yonk, weave 0.7.1 and Mergiraf 0.20.0
as the merge driver (`yonk bench --driver`), on one machine. Conflicts are
counted in files, in every language, including files a tool cannot parse.
"Removed" means Git left the file conflicted and the tool merged it cleanly;
"added" means Git merged the file cleanly and the tool conflicted on it.
Git rerere and Gitslice are not in the table: rerere only replays
resolutions recorded earlier, and Gitslice is a server, not a merge driver.

| Benchmark | Git (line merge) | weave | Mergiraf | Yonk |
| --- | --- | --- | --- | --- |
| Human merges: newest 100 merges of 20 pinned repos (1,989 merges), conflicted files removed | 598 conflicted files, the baseline ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 60 removed (10.0%), 13 added ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 103 removed (17.2%), 4 added ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 223 removed (37.3%), 0 added ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) |
| Code files only, same run | 277 conflicted files ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 39 removed ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | **70 removed**: Mergiraf merges more code than Yonk ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)) | 40 removed ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) |
| Config (mostly `package.json`) and changelogs, same run | 170 config and 88 changelog files conflicted ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 3 config, 2 changelogs ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 10 config, 3 changelogs ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 83 config, 82 changelogs; most of Yonk's lead, mostly in express ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)) |
| False clean merges among the conflicts each tool removed (human merges, then agent PRs) | Not applicable: Git left these files conflicted ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 0 and 0 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each), [agent PRs](BENCHMARK.md#agent-prs-17-repos-305-merges)) | 5 and 2: a use of a name the other side renamed or removed, or a test defined twice ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each), [agent PRs](BENCHMARK.md#agent-prs-17-repos-305-merges)) | 0 and 0. An earlier run (1,500 merges of 5 repos) found 2 among the 7 conflicts Yonk removed then; both are fixed on main ([BENCHMARK.md](BENCHMARK.md#2026-12-12-five-repos-after-never-worse-than-git-bead-yonk-9h9), [yonk check](BENCHMARK.md#2026-12-12-does-yonk-check-flag-the-two-false-clean-merges-bead-yonk-fk44)) |
| Removed conflicts whose clean result differs from the human merge commit, same run | Baseline ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 17 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 33 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 88: 14 order only, 42 where the human also edited, 32 content; 72 of the 88 are express. Not hand-triaged in this run ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) |
| Agent PRs: 305 merges of PRs by coding agents in 17 repos | 26 conflicted files, all in 5 squash merges of stacked PRs ([BENCHMARK.md](BENCHMARK.md#agent-prs-17-repos-305-merges)) | **11 removed**, 6 added ([BENCHMARK.md](BENCHMARK.md#agent-prs-17-repos-305-merges)) | 4 removed, 1 added ([BENCHMARK.md](BENCHMARK.md#agent-prs-17-repos-305-merges)) | 2 removed, 0 added. Conflicted on one real break that Git, weave, Mergiraf and GitHub all merged (home-assistant/core #193399) ([BENCHMARK.md](BENCHMARK.md#agent-prs-17-repos-305-merges)) |
| Time for the 1,989 human merges, seconds | Every run replays Git too, so it has no separate time ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 594 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 675 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 576. A wash: the replay, not the driver, dominates ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)) |

Where Yonk loses ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)):

- **Code files**: Mergiraf removes 70 of the 277 code conflicts, Yonk 40
  and weave 39. Without express, Mergiraf removes 70 to Yonk's 62. Mergiraf
  merges inside a function at the syntax-tree level; Yonk leaves a function
  both sides edited conflicted. Mergiraf pays for it with 5 confirmed false
  clean merges where Yonk has none.
- **Agent PRs**: weave removes 11 of the 26 conflicted files to Yonk's 2,
  mostly files that both sides of a stacked PR edited. weave also adds 6
  conflicts there, and Yonk none. The agent corpus is small: 26 conflicted
  files in 5 merges, so treat these percentages as anecdotes.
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
  In the later head-to-head run on 1,989 merges and 305 agent PRs, Yonk had
  no confirmed false clean merge and Mergiraf had 7; on the agent PRs, weave
  removed more conflicts than Yonk (11 to 2)
  ([BENCHMARK.md](BENCHMARK.md#2026-12-14-git-yonk-weave-and-mergiraf-head-to-head-bead-yonk-slg73)).
  `yonk setup` installs git hooks that run `yonk check` on every merge
  before it is committed; keep them on rather than trusting a clean result
  alone.
  Yonk also merges lockfiles and coordinates agents through claims, and it
  runs only on your machine.
- **A hosted source-control server built for agents**: Gitslice replaces the
  server side of your workflow rather than the merge driver.
