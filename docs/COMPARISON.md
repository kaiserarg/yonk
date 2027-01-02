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
| Lockfile and config merging | Text merge. The `union` driver can be set per path in `.gitattributes` ([gitattributes](https://git-scm.com/docs/gitattributes#_built_in_merge_drivers)) | Replays past resolutions only ([git-rerere](https://git-scm.com/docs/git-rerere)) | Entity-level merges for JSON keys, YAML, TOML, XML, CSV and INI; lockfiles are not named ([README](https://github.com/Ataraxy-Labs/weave)) | Structured merges for JSON, YAML, TOML, `go.sum` and `requirements.txt`; other lockfiles are not named ([supported languages](https://mergiraf.org/languages.html)) | A `merge.yaml` rule can regenerate a lockfile (for example `package-lock.json`) in CI and recheck it when the base changes ([site](https://gitslice.io/)) | Key-level merges for JSON, YAML, TOML and `.env` in the `aura-merge` crate, which skips lockfiles ([aura-merge](https://github.com/naridon-inc/aura/blob/master/crates/aura-merge/README.md)). The Git driver's installed patterns cover code files only ([merge_driver.rs](https://github.com/naridon-inc/aura/blob/2543028a890be859c561774d5d0d58d7f44a7d66/src/merge_driver.rs)) | Key-wise merges for `package.json` and `package-lock.json`, block merges for `Cargo.lock`, `uv.lock`, `poetry.lock` and `yarn.lock`, keyed merges for `pnpm-lock.yaml` and `bun.lock`, a set merge for `go.sum` and a union merge for changelogs. A file it cannot reproduce byte for byte goes to the line merge ([structured/mod.rs](../crates/yonk-core/src/structured/mod.rs)) |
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

## Merge queues

`yonk queue` also competes with a second set of tools: merge queues, which
test each pull request on the main it will land on. This table compares it with
[GitHub's merge queue](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue), [Mergify](https://docs.mergify.com/merge-queue) and
[Trunk](https://docs.trunk.io/merge-queue). The rival cells come from each product's own public pages, read
on December 29, 2026. We have not run any of these queues against each other,
so there are no speed or cost numbers here. "Not documented" means the pages we
cite do not describe it.

| Feature | GitHub merge queue | Mergify | Trunk | Yonk (`yonk queue`, preview) |
| --- | --- | --- | --- | --- |
| Where it runs | Part of GitHub; your checks run in GitHub Actions or another CI provider ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | A GitHub App with a dashboard ([setup](https://docs.mergify.com/merge-queue/setup)) | A GitHub App with a web app; your CI runs the tests ([getting started](https://docs.trunk.io/merge-queue/getting-started)) | No server: the queue is a Git ref, run by a GitHub Actions workflow or by `yonk queue run` ([guide](guides/merge-queue.md)), ([queue/mod.rs](../crates/yonk/src/queue/mod.rs)) |
| Code hosts | GitHub ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | GitHub only ([llms.txt](https://docs.mergify.com/llms.txt)) | GitHub, and GitLab.com in beta ([GitLab setup](https://docs.trunk.io/merge-queue/getting-started/gitlab)) | The workflow, labels and comments are for GitHub ([guide](guides/merge-queue.md)); the CLI works on local refs or a Git remote ([queue/mod.rs](../crates/yonk/src/queue/mod.rs)) |
| Testing several at once | Each entry is tested with the ones ahead of it, with 1 to 100 CI builds at a time ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | Speculative "parallel checks", each on top of the ones ahead ([performance](https://docs.mergify.com/merge-queue/performance)) | Predictive testing on top of the PRs ahead ([predictive testing](https://docs.trunk.io/merge-queue/optimizations/predictive-testing)), with a set testing concurrency ([settings](https://docs.trunk.io/merge-queue/administration/advanced-settings)) | One batch at a time by default. With `--parallel N`, up to N, each built on the one before it; pull requests that overlap are never tested side by side ([guide](guides/merge-queue.md#test-several-batches-at-once), [train.rs](../crates/yonk-core/src/queue/train.rs)). Not yet in a release |
| Batching into one CI run | Not documented: merge limits group merges into the branch and do not combine CI builds ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | Yes, with `batch_size` ([batches](https://docs.mergify.com/merge-queue/batches)) | Yes, off by default ([batching](https://docs.trunk.io/merge-queue/optimizations/batching)) | Yes: up to 8 PRs by default whose changes don't overlap ([guide](guides/merge-queue.md)) |
| Telling unrelated PRs apart | Not documented ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | Scopes, from file patterns you write or from your build tool ([scopes](https://docs.mergify.com/configuration/scopes)) | Parallel queues, from the impacted targets you upload for each PR (Bazel, Nx or the API) ([parallel queues](https://docs.trunk.io/merge-queue/optimizations/parallel-queues)) | Nothing to configure: it reads which functions (or whole files) each PR changes, and PRs that overlap never share a batch ([engine.rs](../crates/yonk-core/src/queue/engine.rs)), ([git.rs](../crates/yonk-core/src/queue/git.rs)) |
| A PR conflicts with one ahead or with the base | A conflict with the base branch removes it from the queue ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | It keeps its place while the PR it conflicts with is ahead ([lifecycle](https://docs.mergify.com/merge-queue/lifecycle)). With `conflict_resolvers` set, Mergify merges lockfiles, changelogs and source files by structure (Python by imports and functions), except under a rebase merge ([conflict resolution](https://docs.mergify.com/merge-queue/conflict-resolution)) | A PR with conflicts that stop the test branch is to be rebased or merged by its author and queued again ([failed PRs](https://docs.trunk.io/merge-queue/using-the-queue/handle-failed-pull-requests)) | The batch is merged with the Yonk driver, function by function ([git.rs](../crates/yonk-core/src/queue/git.rs)); a conflict it cannot merge cuts the batch short or splits it, and a PR that fails alone is sent back ([engine.rs](../crates/yonk-core/src/queue/engine.rs)) |
| When a test fails | The PR is removed and the ones behind it are rebuilt without it ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | A failed batch is split to find the PR at fault ([batch failures](https://docs.mergify.com/merge-queue/batches/failures)) | A failed batch is bisected ([batching](https://docs.trunk.io/merge-queue/optimizations/batching)) | A failed batch is split in halves; before a PR is sent back, main itself is tested, and PRs are held if main is broken ([guide](guides/merge-queue.md)) |
| Flaky tests | An option lets a failed PR merge in a group whose last PR passed ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | Quarantine in Test Engine, and a later batch that passes can clear a failed one ([batch failures](https://docs.mergify.com/merge-queue/batches/failures)) | Anti-flake protection ([docs](https://docs.trunk.io/merge-queue/optimizations/anti-flake-protection)) and re-runs of failed jobs ([re-run](https://docs.trunk.io/merge-queue/using-the-queue/rerun-failed-checks)) | A PR that fails on its own is tested once more by default ([guide](guides/merge-queue.md)); no quarantine or flaky-test dashboard is documented ([guide](guides/merge-queue.md)) |
| Urgent PRs | Jump to the top, which rebuilds the PRs in progress ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | Priority rules ([priority](https://docs.mergify.com/merge-queue/priority)) | A priority on each PR ([priority](https://docs.trunk.io/merge-queue/optimizations/priority-merging)) | `yonk queue enqueue --front`; the batch being tested is not interrupted ([CLI](CLI.md#yonk-queue-enqueue)) |
| Reviews and required checks | A PR must pass the required branch protection checks before it can be queued ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | Works with GitHub branch protections and rulesets ([setup](https://docs.mergify.com/merge-queue/setup)) | Admits a PR only when GitHub marks it ready to merge, required reviews included ([branch protection](https://docs.trunk.io/merge-queue/getting-started/configure-branch-protection)) | The Action lands a PR only if GitHub confirms that someone who can push added the `queue` label and that the PR has the approvals its branch requires (`verify-entries`, on by default; [guide](guides/merge-queue.md#what-github-has-to-confirm), [action.yml](../action/queue/action.yml)). A `review` rule in `.yonk/policy.json` also holds a PR until a person approves it ([guide](guides/merge-queue.md#rules-that-ask-for-a-review)). Required status checks are left to GitHub's rulesets, and a protected main needs a key that may bypass its update rule ([guide](guides/merge-queue.md#protected-main)). Outside the Action, `yonk queue run` asks GitHub only through a `--verify-cmd` you write ([CLI](CLI.md#yonk-queue-run)) |
| Merge method | Merge, rebase or squash ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | Merge, squash, rebase, fast-forward or merge-batch ([merge strategies](https://docs.mergify.com/merge-queue/merge-strategies)) | Squash (default), merge commit or rebase ([settings](https://docs.trunk.io/merge-queue/administration/advanced-settings)) | A merge commit per PR (default), or one commit per PR with `--method squash`; no rebase ([guide](guides/merge-queue.md#one-commit-per-pull-request)), ([CLI](CLI.md#yonk-queue-run)) |
| Price | Public repositories of organizations; private ones need GitHub Enterprise Cloud ([docs](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)) | Free for open source and for private teams of up to 5; Max is $21 per seat a month, or $18 billed yearly ([pricing](https://mergify.com/pricing)) | Free for up to 5 committers; Team, without that limit, is listed at $0 per committer a month, and Enterprise has a custom price ([pricing](https://trunk.io/pricing)) | Free, Apache-2.0 ([Cargo.toml](../Cargo.toml)); you pay for the CI minutes it uses ([guide](guides/merge-queue.md)) |

Where the others are ahead:

- **Throughput under slow CI**: all three start tests of later PRs before the
  earlier ones finish. Yonk does so only with `--parallel`, which is off by
  default, and on one machine unless your own workflow runs the tests
  ([guide](guides/merge-queue.md#test-several-batches-at-once)).
- **Product around the queue**: Mergify and Trunk have web dashboards
  ([Mergify](https://docs.mergify.com/merge-queue/monitoring), [Trunk](https://docs.trunk.io/merge-queue/administration/metrics)).
  Yonk has `yonk queue status` and `yonk queue stats`, and one comment on each
  pull request ([guide](guides/merge-queue.md)).
- **Branch rules**: see "Reviews and required checks" above. Yonk
  checks the approvals that your main requires, but not its required status
  checks, and it sends every pull request back if a ruleset asks for an approval
  by named reviewers or by someone who did not push last
  ([guide](guides/merge-queue.md#what-github-has-to-confirm)).

Where Yonk is different: it needs no extra account or service, it finds which pull
requests are independent from the functions they change, and it builds each
batch with the same merge driver you use locally ([guide](guides/merge-queue.md),
[git.rs](../crates/yonk-core/src/queue/git.rs)).

## Benchmark

These numbers come from two sections of BENCHMARK.md: the human merges
from the [2026-12-14 head-to-head](BENCHMARK.md#2026-12-14-git-yonk-weave-and-mergiraf-head-to-head-bead-yonk-slg73), and the agent PRs
from the [2026-12-30 replay](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3) of all 19 repos on Yonk main `21c0a1b3`, where only the conflicted files were merged again.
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
| False clean merges among the conflicts each tool removed (human merges, then agent PRs) | Not applicable: Git left these files conflicted ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 0 and 4 of the 122 agent-PR results read ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each), [agent PRs](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)) | 5 and 20 of the 155 agent-PR results read: mostly a name declared or imported twice, or a use of a name the other side removed ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each), [agent PRs](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)) | 0 and 0, with all 237 agent-PR results read and 2 unsure. The build of the 2026-12-25 run had 2, both left in conflict now; the one known wrong merge of these repos still open is in a file git merges cleanly, and wrong there too ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each), [agent PRs](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)). An earlier run (1,500 merges of 5 repos) found 2 among the 7 conflicts Yonk removed then; both are fixed on main ([BENCHMARK.md](BENCHMARK.md#2026-12-12-five-repos-after-never-worse-than-git-bead-yonk-9h9), [yonk check](BENCHMARK.md#2026-12-12-does-yonk-check-flag-the-two-false-clean-merges-bead-yonk-fk44)) |
| Removed conflicts whose clean result differs from the human merge commit, same run | Baseline ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 17 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 33 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 88: 14 order only, 42 where the human also edited, 32 content; 72 of the 88 are express. Not hand-triaged in this run ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) |
| Agent PRs: 1,354 entries (merges and pairs of open PRs) of 19 repos ([agent PRs](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)) | 493 conflicted files ([agent PRs](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)) | 133 removed (26.9%) ([agent PRs](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)) | 178 removed (36.1%) ([agent PRs](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)) | **237 removed (48%)**, the most of the three ([agent PRs](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)) |
| Time for the 1,989 human merges, seconds ([BENCHMARK.md](BENCHMARK.md#2026-12-14-git-yonk-weave-and-mergiraf-head-to-head-bead-yonk-slg73)) | Every run replays Git too, so it has no separate time ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 594 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 675 ([BENCHMARK.md](BENCHMARK.md#human-merges-20-repos-newest-100-merges-each)) | 576. A wash: the replay, not the driver, dominates ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)) |

Where Yonk loses ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)):

- **Code files**: Mergiraf removes 70 of the 277 code conflicts, Yonk 40
  and weave 39. Without express, Mergiraf removes 70 to Yonk's 62. Mergiraf
  merges inside a function at the syntax-tree level; Yonk leaves a function
  both sides edited conflicted. Mergiraf pays for it with 5 confirmed false
  clean merges where Yonk has none
  ([BENCHMARK.md](BENCHMARK.md#where-yonk-loses)).
- **Agent PRs**: Yonk removes the most files, but not every file a rival does.
  Of the 493 conflicted files, Mergiraf removes 178, weave 133 and Yonk 237; 34 of
  Mergiraf's and 20 of weave's stay conflicted with Yonk
  ([BENCHMARK.md](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)).
  Mergiraf has 20 false clean merges among the 155 results read, weave 4 among 122 and
  Yonk 0 among 237; every file Yonk removed was read, and only part of the results of
  weave and Mergiraf.
- **Wrong merges open today**: one where git conflicts and Yonk does not (flask
  `daca74d93a0e`, on human merges), and one that git gets wrong too (temporal
  `7d9a9c94209c`)
  ([BENCHMARK.md](BENCHMARK.md#2026-12-30-the-open-wrong-clean-merges-replayed-on-main-cd3e0519)).
  The two wrong merges of the 2026-12-25 agent-PR run, vscode `613fe2ad5a63` and
  litellm `ad95a9a7cd0a`, are left in conflict by the 2026-12-30 replay
  ([BENCHMARK.md](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)).
- **Agent PRs, the full bench**: the numbers above count the files git leaves
  conflicted. The full bench, which also shows conflicts a tool adds over git, was last
  run on the older build of the 2026-12-25 run, where it covers 19
  of the corpus's 19 repos (1,354 merges and pairs, none skipped). On the 19,
  Yonk adds 11 conflicts over git, weave 52 and Mergiraf 3, and Yonk catches 4 breaks that
  git merges clean. One of weave's added conflicts and one of Mergiraf's, in the same litellm
  file, are right: git and Yonk merge it clean and break it
  ([BENCHMARK.md](BENCHMARK.md#the-full-bench-on-the-repos-that-finished)).
  The older runs of 17 repos had Yonk add 6, weave 44 and Mergiraf 2
  ([BENCHMARK.md](BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-the-agent-pr-repos-left-out-bead-yonk-rk03r)).
- On human merges, Yonk's lead in total removed files comes from `package.json` and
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
- **A merge queue**: if your team is on GitHub and a queue it already has
  fits, use it, and keep Yonk as the merge driver on your machines. `yonk queue`
  is for a queue with no service that batches by function; see
  [Merge queues](#merge-queues).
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
  On the agent PRs of 19 repos, Yonk had 0 among 237 removed conflicts, all read
  (2 unsure), weave 4 among the 122 read and Mergiraf 20 among the 155 read. Yonk
  removed the most conflicts: 237 to Mergiraf's 178 and weave's 133
  ([BENCHMARK.md](BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)).
  The 2026-12-25 build had 2 (vscode `613fe2ad5a63` and litellm `ad95a9a7cd0a`)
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
