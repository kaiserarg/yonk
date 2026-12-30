# Stop Renovate and Dependabot PRs from conflicting with each other

Two dependency-bot PRs are open. Both bump `express` in `package.json`, one to
`^4.21.1` and one to `^4.19.2`. You merge the first one, and the second now
conflicts on a line that only ever changes one way: up. The same happens
when `pre-commit autoupdate` runs on two branches, or when two pip-compile
runs pin `requests` to different versions. Someone (or a bot rebase) has to
open the PR again just to pick the higher number.

With Yonk as the merge driver, these merges are clean: when both sides
bumped the same dependency to different versions, Yonk keeps the higher one.

## The setup: one line

In your repository, on the default branch:

```bash
yonk setup && git add .gitattributes && git commit -m "chore: merge with Yonk"
```

`yonk setup` registers the merge driver in `.git/config` and routes
`package.json`, `requirements*.txt`, `.pre-commit-config.yaml` (and the
lockfiles, `go.mod`, code files and changelogs) to it in `.gitattributes`.
Install Yonk first with `npm i -g yonk-cli` or `cargo install yonk --version 0.0.1-beta.1`.

The driver runs wherever git merges or rebases: on your machine, in a merge
queue job, or in a CI job that rebases bot branches. GitHub's own merge
button and its "update branch" use GitHub's merge, not your merge driver, so
for those Yonk only helps once a person or a job merges with git.

## See it first (10 seconds)

[`dependency-bots.sh`](dependency-bots.sh) builds a throwaway repository with
a Renovate-style branch and a Dependabot-style branch, merges both with
plain git and with Yonk, and prints both results:

```bash
bash docs/guides/dependency-bots.sh            # or pass a directory: ... /tmp/demo
```

```text
== 4. Plain git: merge both branches in a clone without Yonk
plain git: renovate/deps merged cleanly
plain git: dependabot/deps CONFLICTS in .pre-commit-config.yaml package.json requirements.txt
--- package.json in the plain clone:
<<<<<<< HEAD
    "express": "^4.21.1",
    "typescript": "^5.4.5",
=======
    "express": "^4.19.2",
    "typescript": "^5.6.2",
>>>>>>> origin/dependabot/deps

== 5. Yonk: merge both branches into main
yonk: renovate/deps merged cleanly
yonk: dependabot/deps merged cleanly

== 6. Result
versions on main after the Yonk merge (the higher of the two bumps):
  express     ^4.21.1
  typescript  ^5.6.2
  flask       ==3.1.0
  requests    ==2.32.3
  ruff        v0.6.9
  pre-commit-hooks v5.0.0
...
RESULT yonk=clean plain-git=conflict
```

Each bot wins some bumps and loses others, so the result is not "take one
side": every dependency ends at its own higher version.

## What Yonk does

When the same value was bumped on both sides, Yonk compares the two new
versions and keeps the higher one. The rule lives in one place,
[`bump.rs`](../../crates/yonk-core/src/structured/bump.rs), and each file
format uses it:

| File | What is resolved | Version scheme |
| --- | --- | --- |
| `package.json` | a dependency in `dependencies`, `devDependencies`, `peerDependencies` or `optionalDependencies`, and the package's own `version` | npm semver, with the same prefix on both sides (`^`, `~`, `>=`, ...) |
| `requirements*.txt`, `constraints*.txt`, and `*.txt` / `*.in` under `requirements/` | an `==` pin, with its `# via` lines | PEP 440 |
| `.pre-commit-config.yaml` | the `rev:` of a `- repo:` entry, when `rev:` is the only change on both sides | release tags (`v1.2.3`, `v4`) |
| `Cargo.lock`, `uv.lock`, `poetry.lock` | a registry package bumped on both sides, when nothing else about it differs | semver, PEP 440 |

Everything else in those files merges as before: changes on one side are
taken, keys or lines added on both sides are both kept, and real
disagreements stay conflicts. The table of every structured merge is in
[HOW_IT_WORKS.md](../HOW_IT_WORKS.md#2-structured-drivers-for-lockfiles-manifests-and-changelogs).

### Every bump it took is reported

Taking the higher version is a policy, so Yonk never does it silently. The
merge driver prints one line per bump on stderr, which `git merge` and
`git rebase` show with their own output. Merging the Dependabot branch after
the Renovate one in the demo prints:

```text
yonk: package.json: took higher dependencies.express (^4.21.1 vs ^4.19.2)
yonk: package.json: took higher devDependencies.typescript (^5.4.5 vs ^5.6.2)
yonk: requirements.txt: took higher requests (2.32.3 vs 2.32.0)
yonk: requirements.txt: took higher flask (3.0.3 vs 3.1.0)
yonk: .pre-commit-config.yaml: took higher https://github.com/astral-sh/ruff-pre-commit (v0.5.0 vs v0.6.9)
yonk: .pre-commit-config.yaml: took higher https://github.com/pre-commit/pre-commit-hooks (v4.6.0 vs v5.0.0)
```

The two versions are ours, then theirs. The same bumps are recorded in the
merge's provenance, so `yonk explain` lists each one later as a `bump` entry
(`theirs: ^5.6.2 (higher, taken)`), and `yonk explain --json` gives them to
an agent or a bot as `"kind": "bump"`. Provenance is recorded once
`yonk explain --install-hooks` has run in the repository. Without it,
`git diff HEAD^1 -- package.json requirements.txt` still shows which
versions the merge kept.

### Opting out: `merge.yonk.bumps`

If your team wants every double bump to stop for a person, turn the policy
off for the repository:

```bash
git config merge.yonk.bumps conflict   # default: higher
```

With `conflict`, a file where a dependency was bumped on both sides merges
exactly as plain git would, with git's conflict markers, and nothing is
reported. Files with no double bump still get Yonk's structured merge. Use
`git config --global` to make it your default everywhere.

To opt out for one file only, route that file back to git's own merge with a
line after Yonk's block in `.gitattributes`:

```text
package.json merge=text
```

Later lines in `.gitattributes` win, so this keeps Yonk for every other file.

## What still conflicts

The rule only answers when the choice is obvious. Whatever
`merge.yonk.bumps` says, Yonk keeps the conflict, exactly as git would, when:

- **One side bumps and the other removes** the dependency. Keeping the bump
  would undo the removal; dropping it would lose the bump.
- **Either side downgrades.** Both new versions must be strictly higher than
  the base; a downgrade is usually deliberate (a pin after a bad release).
- **The two sides write the range differently**: `^4.19.2` against
  `~4.21.1`, `>=2.31` against `==2.32.3`, `v1.2` against `1.3`. Changing the
  operator is a policy change, not a bump.
- **A version does not parse** in its scheme: a git URL, a tag like `latest`,
  a commit hash as a pre-commit `rev:`, a pip pin with a `+local` version.
- **Something else changed in the same entry on both sides**, such as a
  pre-commit entry whose hooks or args changed too.
- **Lockfile entries that differ beyond the version.** In `package-lock.json`,
  `yarn.lock`, `pnpm-lock.yaml` and `bun.lock` two bumps of one package usually also
  change its `resolved` URL and `integrity` on both sides. Those stay
  conflicts; regenerate the lockfile (`npm install`) after the manifest
  merges, which is what Renovate and Dependabot do on a rebase anyway.

A Yonk conflict is written with the same markers as git's, so resolve it the
way you always have.
