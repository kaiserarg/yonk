# Changelog

All notable changes to Yonk are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Until 1.0, minor versions may contain breaking changes.

## [Unreleased]

Everything on `main` ahead of the first release (the workspace is at
`0.0.1`). Grouped by area.

### Added

#### CI

- `yonk ci savings` reads a repository's GitHub Actions history and says which
  workflows cost a lot and catch almost nothing by themselves, and what running
  them every few hours instead of on every push saves. See
  [docs/guides/ci-savings.md](docs/guides/ci-savings.md).

#### Merge engine

- Entity-level 3-way merge: TypeScript/JavaScript (including `.tsx` and
  `.jsx`), Python, Go and Java files are split into functions, classes,
  methods and other top-level entities with tree-sitter, matched across
  base, ours and theirs (including renames and moves), and merged entity by
  entity. Each version is parsed once.
- Language packs: one `LanguagePack` trait per language, detection by
  extension or exact file name, and per-pack match options. See
  [docs/LANGUAGE_PACKS.md](docs/LANGUAGE_PACKS.md).
- Pure-Rust line-level 3-way merge, used for every other file and as the
  fallback: histogram diff like `git merge`, git's diff tie heuristics,
  `merge`, `diff3` and `zdiff3` conflict styles, custom marker size, and a
  cost limit that keeps pathological inputs fast.
- Never worse than git: Yonk takes git's clean line merge when the entity
  merge would conflict, and any error in the entity merge falls back to the
  line merge.
- Safety rules against false clean merges: deleting code on one side while
  the other side changes, moves or wraps it is always a conflict. So is a
  clean line merge that doesn't parse though all three versions do.
- Where Git conflicts, a clean result must have every line as often as the
  three versions allow. If a deleted line is back or a line is doubled or lost,
  Git's conflict is the answer (`lines-not-kept` in `--json`).
- Semantic checks after a merge: a reference to a symbol the other side
  renamed or deleted, a definition added twice, and a definition both sides
  edited, within a file and across the files of a merge.
- Library modules for an append-only, tamper-evident audit log of agent
  merges and for policy rules on paths, entities and actors.

#### Structured drivers

- Key-wise merge of `package.json`, `package-lock.json` and
  `npm-shrinkwrap.json`.
- Block-keyed merge of `Cargo.lock`, `uv.lock`, `poetry.lock` and
  `yarn.lock` (v1 and berry).
- Set merge of `go.sum`.
- Changelogs (`CHANGELOG`, `CHANGES`, `HISTORY`, `NEWS` in their usual
  extensions): entries both sides added at the same place are both kept.
- Every structured driver falls back to the line merge on input it does not
  fully understand, and never turns a structural conflict into a clean merge.

#### CLI

- The goose is on `yonk stats --card`, at the end of `yonk demo` in a colored
  terminal, and on the comments Yonk's GitHub Actions leave on pull requests.
  The card no longer shows an estimate of saved tokens.
- `yonk setup`: register Yonk as a Git merge driver (git config and
  `.gitattributes`).
- `yonk merge`: the merge driver entry point (`%O %A %B %P`, `--marker-size`,
  `-o/--output`); exits 1 when conflicts remain.
- `yonk init`: adopt Yonk in one command; `--agent` detects the agent
  harness and installs its hooks, skill, MCP server and merge driver
  (for Claude Code, the post-edit `yonk claim --auto` hook too);
  `--undo` reverts it.
- `yonk claim` and `yonk who`: a claim board of files and symbols agents are
  editing, shared across machines through a Git ref (`--sync`, `--remote`).
- `yonk who --from-hook`: per-edit radar for Claude Code. Reads a
  `PreToolUse` payload and tells Claude about other agents' live claims on
  the file it is about to edit; the Claude plugin runs it before each edit.
- `yonk mcp`: an MCP server exposing the `claim` and `who` tools (`--repo`).
- `yonk radar`: before editing, report which other worktrees or branches
  already changed the same entity.
- `yonk check`: after a merge, flag breaks across files.
- `yonk bench`: replay a repository's past merges with git and with Yonk and
  report the conflicts Yonk removes or adds (`--json`).
- `yonk stats`: local merge totals, a README badge (`--badge`) and a
  shareable SVG card (`--card`). Nothing is sent anywhere.
- `yonk demo`: an offline 30-second demo of parallel agent branches merging
  with git, then with Yonk.

#### Integrations

- Claude Code, Codex, Cursor and OpenCode: hooks, skill, rules and MCP
  configs, plus an AGENTS.md snippet and a Claude Code plugin. See
  [integrations/README.md](integrations/README.md).
- Orchestrator worktree hook for Conductor, Vibe Kanban, OpenHands and
  Claude Squad. Claude Squad has no setup hook, so a git `post-checkout`
  hook (`yonk-post-checkout.sh`) sets up each worktree it creates.
- Jujutsu (`jj`) merge tool support; Yonk works through rebase,
  cherry-pick, `pull --rebase` and `stash pop`.
- A GitHub Action that runs `yonk check` on every pull request.
- Agent directory listings, an MCP registry entry and `llms.txt`.

#### Distribution

- Release workflow: binaries for five platforms, a GitHub Release, crates.io
  publish, the `yonk-cli` npm packages and a Homebrew tap. See
  [docs/RELEASING.md](docs/RELEASING.md).
- One-line install script and self-hosted runner packaging.
- YonkBench and the agent-PR benchmark corpus. See
  [docs/BENCHMARK.md](docs/BENCHMARK.md).
- Token benchmark (`bench/tokens/run.sh`): agent tokens with and without
  Yonk for merge conflicts, function reads, edits, renames and the drift
  radar, counted with real tokenizers, including where Yonk costs more. See
  [docs/bench/TOKENS.md](docs/bench/TOKENS.md).

[Unreleased]: https://github.com/kaiserarg/yonk/commits/main
