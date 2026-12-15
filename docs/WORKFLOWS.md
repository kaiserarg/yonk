# Yonk outside `git merge`: rebase, cherry-pick, pull --rebase, stash pop, jj

Short answer: yes. Once `yonk setup` has registered the merge driver, every git
command that replays changes through git's merge machinery calls Yonk, not
just `git merge`. Jujutsu doesn't call git merge drivers, so there you resolve
with `jj resolve --tool yonk` after `jj rebase` (see [jj.md](jj.md)).

The end-to-end tests in `crates/yonk/tests/workflows.rs` prove this. Each flow
runs in a temp repo on a fixture where git's line merge conflicts: two sides
each append a different function to the same file. Each flow is checked twice:

- **without Yonk** it must conflict, so the fixture really is a false conflict;
- **with Yonk** (registered by running the real `yonk setup`) it must finish on
  its own, keep the base and both functions exactly once, and leave no
  conflict markers and no half-finished rebase, cherry-pick or stash.

A real conflict, where both sides change the same expression, must still stop
the flow with conflict markers. Yonk resolves false conflicts and leaves real
ones to you.

## Results

| Flow | Fixture | Plain git / jj | With Yonk | Real conflict still stops |
|---|---|---|---|---|
| `git rebase main` | TypeScript | conflicts, rebase stops | clean, linear history | yes |
| `git cherry-pick feature` | Python | conflicts | clean, commit created | not separately tested (same replay path as rebase) |
| `git pull --rebase origin main` | Go | conflicts, rebase stops | clean, local commit on top of the pulled one | not separately tested (same replay path as rebase) |
| `git stash pop` | TypeScript | conflicts, stash kept | clean, stash dropped, change unstaged | yes, stash kept |
| `jj rebase` then `jj resolve --tool yonk` | Python | `jj rebase` leaves a conflicted commit | resolved, no conflicted commits left | yes, commit stays conflicted |

Tested with git 2.43 locally and the `ubuntu-latest` git in CI, and jj 0.48.0
(the version pinned in `.github/workflows/jj.yml`).

## How each flow reaches Yonk

- **`git rebase`, `git pull --rebase`, `git cherry-pick`**: each replayed
  commit is a three-way merge (merge-ort), which honours `merge=yonk` in
  `.gitattributes`. In a rebase, "ours" (`%A`) is the branch you rebase onto
  and "theirs" (`%B`) is the commit being replayed, the reverse of a merge.
  For independent additions like these both functions are kept either way;
  only their order in the file can differ from a `git merge`.
- **`git stash pop`** (and `git stash apply`): applying a stash is a
  three-way merge of the stash's base, `HEAD` and the stash, so the driver
  runs. On success git drops the stash as usual; on a real conflict it keeps
  the stash.
- **`git pull --rebase` across clones**: `.gitattributes` travels with the
  repo but git config does not. Every clone needs `yonk setup` once (or
  `yonk setup --global` once per machine) before the driver runs there.
  Without it, git silently falls back to its own line merge.
- **jj**: `jj rebase` (and `jj new a b`, `jj squash`, ...) always uses jj's
  built-in merge and records a conflicted commit instead of failing. Run
  `yonk setup --jj` once, then `jj resolve --tool yonk` (or set
  `ui.merge-editor = "yonk"` and run `jj resolve`). Yonk writes the merged
  file; when a real conflict remains it exits 1, and jj keeps the conflict
  markers Yonk wrote and the commit stays conflicted.

## Running the tests

```bash
cargo test -p yonk --test workflows
# include the jj flows with a jj that isn't on PATH, and fail if it's missing:
YONK_TEST_JJ=/path/to/jj YONK_TEST_JJ_REQUIRED=1 cargo test -p yonk --test workflows
```

The jj tests print `skipping: jj is not installed` and pass when no jj is
found, unless `YONK_TEST_JJ_REQUIRED=1` is set. Nothing touches the network:
the `pull --rebase` remote is a local bare repo, and HOME, git config and jj
config are isolated per test.
