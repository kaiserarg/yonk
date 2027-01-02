# Changelog

All notable changes to Yonk are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Until 1.0, minor versions may contain breaking changes.

## [Unreleased]

### Wrong merges fixed

0.0.1-beta.1 merged each of these cleanly, and the result was wrong. Most are
now conflicts; some merge into the right text. Fixing them also makes a few
merges conflict that beta.1 got right.

#### TypeScript, JavaScript, Python, Go, Java and Rust

- One side deleted a statement in a function, callback or `case`, the other moved it: it came back.
- One side deleted a one-line field, variant, type member or grouped constant, the other moved it: it came back.
- One side moved an item in a list, array or argument list, the other removed or moved it: it came back or was there twice.
- One side changed a function's signature and its calls, the other added a call the old way: the new call did not match the function.
- One side changed a function and the string its calls pass, the other added a call with the old string: the function no longer found anything for it.
- One side deleted or reworded a comment, the other changed code next to it: the old or reworded comment came back, or was there twice.
- One side removed the `if` around a block, the other moved its closing brace: the result had a syntax error.

#### TypeScript and JavaScript

- Both sides added the same key to a `new Map([...])` written with `as const`, `satisfies`, `!` or parentheses, or spelled two ways (`0` and `-0`): the key was there twice and one value was lost.
- One side added an enum member without a value, the other changed what it counts from (further up, in a renamed or namespaced enum): the member got a number that neither side meant.
- Both sides gave an old enum member a different place to count from: one side's number was lost.
- Both sides added one class member in two spellings (`k` and `'\x6b'`): it was there twice.

#### Imports (TypeScript, JavaScript, Python, Go and Rust)

- Both sides moved or added one import at different places: it was imported twice (TypeScript, JavaScript, Go, Rust).
- Each side removed a different one of two imports of one name: nothing imported the name any more (Python, TypeScript).
- One side's new code used a name, also a builtin such as `open`, that the other side's new import took over: the code meant something else (Python, Go, JavaScript, TypeScript).

#### Deleted, moved and renamed definitions

- One side deleted a top-level statement, function, class or constant, the other moved it, renamed it or moved and edited it: the delete was lost (Python, JavaScript, TypeScript).
- One side renamed a function or constant, the other moved it: the move was lost (TypeScript).
- One side moved a method to another class, the other moved code too: the method stayed where it was, or one side's new place was silently picked (Java, Python, TypeScript).
- One side added a method, the other added or replaced a class near it: the method landed in the wrong class (Java, JavaScript, Python, TypeScript).
- One side changed a class that the other deleted and that also added a similar one: the change landed in the new class (Python).
- One side edited a method, the other added a copy or an overload above it: the edit landed in the copy (Python, Java).
- One side left a few lines of a function that the other side deleted, or both deleted: they came back (Python, Go, Rust).
- Both emptied a function and one moved a line into a new one: the deleted lines came back (Python, TypeScript).

#### Code in the wrong place

- New code came out on the other side of a statement, function or class that both sides keep, so it ran or was defined in another order (Python, JavaScript, TypeScript).
- One side added code next to an empty class the other side added: it landed inside the braces, or a class or function moved (TypeScript, JavaScript, Java, Rust).
- One side deleted every function and class, the other added one: it landed above the code it was written after (Python, JavaScript, TypeScript).
- Both added code between two identical blocks: it moved past one of them (Python).
- Both added a function in the middle of one function or class: the lines below were written twice (Python).

#### Python

- Each side deleted another statement of a block that had only comments besides: the block was left empty, which Python refuses.

#### Rust

- Each side put a different value above an enum variant without one: one side's number was lost.

#### JSON and lockfiles

- One side raised `major` and the other `minor` of a version written as parts, in a file with comments, CRLF or trailing commas: the result was a version neither wrote.
- `package-lock.json` or `npm-shrinkwrap.json`: one side deleted a dependency, the other the section or package above it: the dependency came back in another place.
- TOML, JSON, YAML, Markdown, requirements and lockfiles: where Git conflicts and the merge is clean, a deleted line that is back or a doubled section is now Git's conflict. Seen in `uv.lock`, `.pre-commit-config.yaml` and Markdown.

#### Policy checks

- `yonk policy check`, run in a subdirectory with git's `diff.relative` set, allowed a denied change outside that directory.

### If you used 0.0.1-beta.1

A merge beta.1 made may be wrong even though nothing complained. `yonk check`
does not find most of these: it looks for breaks across files, and said `clear`
on the example below. Merge again with a version after beta.1 and compare.

For merge commits, run this in a clone where `yonk setup` has run (it needs git
2.38 or newer, and changes no branch or file you work on):

```sh
for m in $(git rev-list --min-parents=2 --max-parents=2 --since=2026-12-29 HEAD); do
  tree=$(git merge-tree --write-tree "$m^1" "$m^2" | head -n 1)
  git diff --quiet "$tree" "$m" || { echo "== differs: $(git log -1 --format='%h %s' "$m")"; git diff --stat "$m" "$tree"; }
done
```

On a repository where one side of a merge deleted `stop()` from a function, the
other moved it to the end, and beta.1 merged both:

```text
== differs: 994e4bd merge two
 app.py | 3 +++
 1 file changed, 3 insertions(+)
```

`git diff 994e4bd "$(git merge-tree --write-tree 994e4bd^1 994e4bd^2 | head -n 1)"`
then shows the place:

```diff
 def start():
     run()
     last()
+<<<<<<< ours (yonk: start, .git/yonk/conflicts/app.py.json)
+=======
     stop()
+>>>>>>> theirs
```

A file also differs when you resolved a conflict in it by hand or edited the
merge, so read each one. The new merges leave notes about their conflicts in
`.git/yonk/conflicts`; `yonk conflicts` removes those of resolved files.

If `yonk queue` landed your pull requests, `yonk queue recheck` does this for
its landings:

```console
$ yonk queue recheck --since 2026-12-29
DIFFERS #2 022ff92411 (merge): now a conflict
  app.py: start
    git diff 856cd537de034ebcf40727ecd037be23d30cdbe8 022ff924111ba2b45b1c9e01f5c350db5a7cb8e8 -- 'app.py'
2 landings: 1 same, 1 now a conflict, 0 another text, 0 can't say
Only the merged text is compared: the tests, the policy and the `strict` check are not run again.
```

There is no such way for what a rebase, cherry-pick or squash merged: the
commits that went in are usually not in the history any more. If you still have
them (`git reflog`), merge them again the same way; otherwise review the files
that both sides changed.

### Changes that break a setup

- `yonk queue`: each landing now also moves the ref `refs/yonk/landing`, in one
  push with main. Whatever limits which refs the queue's token can push must
  allow it.
- The queue Action has a `verify-entries` input, on by default: with a version
  of Yonk that has `yonk queue run --verify-cmd`, an entry lands only if it is
  an open pull request with the queue's label, added by someone who can push,
  and with the approvals the branch requires. A queue filled with
  `yonk queue enqueue` needs `verify-entries: "false"`.
- `yonk queue run`: a test command that exits with 75 now means "could not
  test" (nobody is sent back, and after two more tries the run ends with exit
  code 4), and 78 means "set up wrong" (the run stops with an error). Before,
  both were failed tests.
- After `yonk queue pause`, every workflow and terminal that uses the queue
  needs a version that knows the pause; beta.1 stops with
  "unsupported queue state version 3".

### Added

- `yonk queue`: `pause`, `resume` and `recheck`; `run` takes `--parallel`,
  `--adaptive-batch`, `--method`, `--fix-command`, `--verify-cmd`,
  `--reviews`, `--record`, `--report-url`, `--stop-after`, `--ci-changes` and
  `--watch-only`; `init` takes `--from-mergify`, `--test-workflow` and
  `--watch-only`.
- Import blocks that both sides rewrote merge as sets of names, and JSON
  entries that differ only in blanks, and CRLF files, merge by key.
- `yonk check` reports new C# code that uses a type name the other side renamed.
- `yonk audit verify --partial`, `yonk policy check --agent-authors`,
  `yonk verify --only` and `yonk ci savings --before`.

### Changed

- A clean line merge that doesn't parse, though all three versions do, is a
  conflict. Where Git conflicts, a clean result must have every line as often
  as the three versions allow (`lines-not-kept` in `--json`).
- The goose is on `yonk stats --card`, at the end of `yonk demo` in a colored
  terminal, and on the comments Yonk's GitHub Actions leave on pull requests.
  The card no longer shows an estimate of saved tokens.

### Fixed

- The merge driver no longer takes minutes on a file in a wide merge.
- The merge driver is faster on large files: it parses each text once.
- A clean merge of a large C# file with many `#if`s takes a third of the time.
- `yonk edit rename` renames getters, setters and Rust fields.
- `yonk explain` leaves out the files of a merge that was undone when `git merge -s ours` then merges the same branch.
- `yonk explain` has the note of a merge of an annotated tag.

## [0.0.1-beta.1] - 2026-12-29

The first published version.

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
  the other side changes, moves or wraps it is always a conflict.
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
- A merge queue (`yonk queue`, with a GitHub Action), and `yonk sync`,
  `land`, `ci`, `verify`, `policy`, `audit`, `resolve`, `conflicts`,
  `preview`, `explain`, `edit` and more: `yonk --help` lists them all.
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

[Unreleased]: https://github.com/kaiserarg/yonk/compare/v0.0.1-beta.1...main
[0.0.1-beta.1]: https://github.com/kaiserarg/yonk/releases/tag/v0.0.1-beta.1
