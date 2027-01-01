# Contributing to Yonk

Thanks for helping. The rules below keep many contributors out of each
other's way and keep the merge engine trustworthy.

Read [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) before changing core code.

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
Found a vulnerability? Don't open an issue: report it privately as
[SECURITY.md](SECURITY.md) explains. Notable changes go in
[CHANGELOG.md](CHANGELOG.md) under `Unreleased`.

## Build and test

You need a stable Rust toolchain (with `rustfmt` and `clippy`) and Python 3.

```bash
bash scripts/verify.sh          # the gate for every change: fmt, clippy -D warnings, tests
cargo test -p yonk-core       # core library tests only
cargo run -p yonk -- --help   # the CLI
```

`scripts/verify.sh` runs what CI runs on a pull request (`.github/workflows/ci.yml`),
and one is only merged when it passes. While you work, `bash scripts/ci/fast-gate.sh`
runs only the tests that belong to the files you changed.

### Minimum supported Rust version (MSRV)

The MSRV is the `rust-version` in the workspace `Cargo.toml` (currently 1.80).
The rules:

- The committed `Cargo.lock` tracks the newest dependency versions, and some
  of them need a newer Rust than the MSRV. That is deliberate: CI and
  `scripts/verify.sh` build on the latest stable toolchain.
- The `msrv` CI job proves the MSRV still builds: it re-resolves the lockfile
  with `CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback` (newest versions
  whose own `rust-version` fits ours) and runs `cargo check --workspace
  --locked` on exactly the MSRV toolchain. The committed `Cargo.lock` is not
  changed, so don't commit a lockfile re-resolved that way.
- Library and binary code must not use a standard-library API or language
  feature newer than the MSRV (for example `Option::is_none_or` needs 1.82,
  `slice::as_chunks` 1.88). Clippy reads `rust-version`, so its lints don't
  suggest them; `clippy::incompatible_msrv` flags uses that slip in.
- Raise the MSRV only on purpose, in its own pull request, when a dependency
  or language feature we want needs it. Never hold back a security fix to
  keep an old MSRV.

## Code layout: one module per feature

- `crates/yonk-core` is the library: parsing, matching, merge, checks, claims.
- `crates/yonk` is the CLI (crate `yonk`, npm `yonk-cli`, command `yonk`).
- Each CLI command has its own module, `crates/yonk/src/<cmd>.rs`, and each
  core feature has its own module, pre-declared in `crates/yonk-core/src/lib.rs`.
  Put new code in the module it belongs to instead of growing `main.rs` or
  `lib.rs`.
- Shared files (`Cargo.toml`, `Cargo.lock`, `lib.rs`, `main.rs`): keep edits
  small and additive. Add a dependency to the crate that needs it, not to the
  workspace, unless two crates share it.
- No `unsafe` (the workspace sets `unsafe_code = "forbid"`), no panics on user
  input (return a `Result`), and no network access at runtime.
- Performance matters: Git calls the merge driver thousands of times a day.
  Parse each version once and avoid needless allocation.

## The one rule that matters most: fallback is sacred

Any error in entity-level merging must fall back to a plain line-level merge,
never to a crash and never to a wrong clean merge. **A false clean merge (Yonk
says "merged" but the result is wrong) is the worst possible bug.** A conflict
is always an acceptable answer; silently losing or mangling someone's change is
not. When in doubt, report a conflict.

Every pull request template has a checkbox for this. Tick it only when you have
thought about how your change could produce a clean result that is wrong.

## Tests

- Every change comes with tests, one or more for each behavior it adds or
  changes.
- Table-driven tests and fixture files are preferred over long hand-written
  cases.

### Adding a merge fixture

Merge fixtures are the best way to report and pin down merge behavior. A case
is a directory under `tests/fixtures/` holding the three inputs and the
expected result, all with the language's file extension:

```
tests/fixtures/<case-name>/
  base.<ext>        # the common ancestor
  ours.<ext>        # the current branch
  theirs.<ext>      # the branch being merged in
  expected.<ext>    # what Yonk must produce
  expect_conflict   # optional, empty marker: the merge must report a conflict
```

Name the case after what it tests, prefixed with the language, for example
`py-both-add-imports` or `ts-rename-vs-edit`. A single test walks the
directory and checks every case, so adding a directory is all it takes. To try
a case by hand, without touching your inputs:

```bash
cargo run -p yonk -- merge base.py ours.py theirs.py file.py --output result.py
echo $?   # 0 = clean, 1 = conflicts remain
```

If `tests/fixtures/` does not exist yet in your checkout, the fixture corpus
has not landed; put the files in your bug report instead and we will add them.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/):

```
feat(core): merge decorators together with their function
fix(cli): exit 1 when the merge driver leaves conflicts
test: add Go fixture for both-sides import additions
docs: explain the claim board TTL
```

## Sign your commits off

Every commit in a pull request from a fork needs a sign-off. It says you have
the right to contribute the change, as the
[Developer Certificate of Origin](https://developercertificate.org) puts it:

```bash
git commit -s                      # adds "Signed-off-by: Your Name <you@example.com>"
git rebase --signoff origin/main   # adds it to the commits you already made
```

The email must be the commit author's. The `DCO` check on the pull request
names any commit that lacks it.

### Generated command tables

The command tables in `llms.txt`, `llms-full.txt` and the agent docs under
`integrations/` are generated from the CLI. Git merges those files with
`merge=union` (see `.gitattributes`), which can bring back a row that main
changed or removed. After merging or rebasing onto main, run:

```bash
cargo test -p yonk --lib agent_docs
```

- If it fails with "regenerated", it has rewritten the tables: check
  `git diff`, commit the files and rerun. In CI it only reports the drift.
- After changing a subcommand, regenerate everything yourself with
  `UPDATE_AGENT_DOCS=1 cargo test -p yonk --lib agent_docs`.
- The two skill references, `integrations/claude-code/skills/yonk/reference.md`
  and `integrations/claude-plugin/skills/yonk/reference.md`, are generated
  whole. Edit their prose in `crates/yonk/assets/reference.md` (leave its
  command table empty), then run the `UPDATE_AGENT_DOCS=1` command above.
  If a merge leaves both versions of a sentence in a generated copy, the same
  command rewrites it.
- `llms.txt`, `llms-full.txt` and `integrations/grok-build/yonk.md` hold their
  own prose, and only their tables are repaired. Read the diff of their prose
  after a merge, because union can keep both versions of an edited line.

## Pull requests

A focused pull request, or a bug report, is welcome. Open an issue first for
larger changes so we can agree on the approach. Anything you notice but don't
do belongs under `## Follow-ups` in the pull request description.

## Reporting bugs

Use the issue forms on GitHub:

- **Bug report**: Yonk crashed, produced a wrong merge, or reported a wrong
  conflict. Include the base, ours and theirs inputs and the output you got.
- **False conflict**: Yonk reported a conflict on a merge it should have
  resolved ("Yonk should have merged this").

Small, self-contained inputs are best: they become merge fixtures.

## License

By contributing you agree that your contributions are licensed under the
Apache License 2.0, the license of this project.
