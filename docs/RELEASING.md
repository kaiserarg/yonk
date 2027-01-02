# Releasing Yonk

One page to ship a version. Pushing a `v*` tag runs
`.github/workflows/release.yml`, which builds the binaries, creates the GitHub
Release and publishes the crates, the npm packages, the Homebrew formula and
the self-hosted runner image. Everything else on this page is the bump
before the tag and the checks after it.

Before the first real release (v0.1.0), run the whole pipeline once on a
throwaway pre-release tag: see [8. Pre-release dry run](#8-pre-release-dry-run-v001-rc1).

Every command below is copy-pasteable. The only value you change is the
version, set once per shell:

```sh
VERSION=0.1.0
```

## 1. One-time setup: secrets and npm

The release workflow reads these repository secrets. Add them under
GitHub > `kaiserarg/yonk` > Settings > Secrets and variables > Actions >
New repository secret, or from a terminal with the `gh` CLI (it prompts for
the value, so the token never lands in your shell history):

```sh
gh secret set CARGO_REGISTRY_TOKEN --repo kaiserarg/yonk
gh secret set HOMEBREW_TAP_TOKEN --repo kaiserarg/yonk
gh secret set PYPI_API_TOKEN --repo kaiserarg/yonk
gh secret list --repo kaiserarg/yonk
```

| Secret | Where to get it | Used for |
| --- | --- | --- |
| `CARGO_REGISTRY_TOKEN` | <https://crates.io/settings/tokens>, scopes `publish-new` and `publish-update`, crates `yonk` and `yonk-core` | `cargo publish` of `yonk-core`, then `yonk` |
| `HOMEBREW_TAP_TOKEN` | <https://github.com/settings/personal-access-tokens>, a fine-grained token with access to `kaiserarg/homebrew-yonk` only, permission Contents: Read and write | the `homebrew` job: pushing `Formula/yonk.rb` to the tap (section 6) |
| `PYPI_API_TOKEN` | <https://pypi.org/manage/account/token/>, an API token (scoped to project `yonk-cli` once it exists) | the `pypi` job in `release.yml`: wheels and sdist of `packaging/pypi`; skipped with a warning when unset |
| `GITHUB_TOKEN` | provided by Actions; nothing to add | creating the GitHub Release and uploading assets |

When `CARGO_REGISTRY_TOKEN` is missing the crates.io step is skipped with a
`::warning::` instead of failing the release, so a release without the secret
still produces the GitHub Release. The Homebrew push (without
`HOMEBREW_TAP_TOKEN`) skips the same way. Never commit a token to the
repository.

### npm: trusted publishing, no token

The `npm` and `node-npm` jobs have no secret. npm trusts the workflow file
`release.yml` of `kaiserarg/yonk` and gives each run a short-lived sign-in
([npm's docs](https://docs.npmjs.com/trusted-publishers/)). Each of the 15
packages needs that trust set once by an owner with two-factor authentication
on.

**Set it within the 2 days before a release that publishes** (a `-beta` or a
stable tag; a `-rc` tag publishes nothing). npm drops a new trust that has not
published within 2 days; after its first publish it stays. npm asks for
two-factor authentication on the first package: choose to skip it for the next
5 minutes.

```sh
npx --yes npm@11 login
for p in yonk-cli yonk-node \
  @yonk/{linux-x64,linux-arm64,darwin-x64,darwin-arm64,win32-x64,win32-arm64} \
  @yonk/node-{linux-x64-gnu,linux-arm64-gnu,linux-x64-musl,linux-arm64-musl,darwin-x64,darwin-arm64,win32-x64-msvc}; do
  npx --yes npm@11 trust github "$p" --repo kaiserarg/yonk --file release.yml --allow-publish --yes
  sleep 2
done
```

On the website it is the package's Settings > Trusted publishing > GitHub
Actions: user `kaiserarg`, repository `yonk`, workflow `release.yml`, no
environment, and `npm publish` allowed.

- **Let it move `next` too** (optional): on the website, turn on "Allow npm
  dist-tag" in the trust of each package. It is off by default, `npm trust` has
  no flag for it, and it needs npm 11.21.0 or newer in the run. While a beta is
  published as `latest` (section 4), the run also points `next` at it. Where
  npm refuses that, the release still succeeds, and a notice on the run gives
  the command for the packages left out. For `yonk-cli` alone, logged in as an
  owner:

  ```sh
  npm dist-tag add yonk-cli@"$VERSION" next
  ```

- An expired trust can't be renewed. `npx npm@11 trust list <package>` shows
  its id, `npx npm@11 trust revoke --id <id> <package>` removes it; then set it
  again.
- Trust can only be set on a package that exists, so the first version of a
  new platform package has to be published by hand.
- Renaming `release.yml` or the repository breaks the trust.

## 2. Bump the version

All crates share the workspace version in the root `Cargo.toml`; the
`yonk-core` dependency line pins the same version (crates.io needs it). Bump
both, refresh `Cargo.lock`, and run the gate:

```sh
git switch main && git pull --ff-only
git switch -c "release/v$VERSION"
perl -pi -e 's/^version = "[^"]*"/version = "'"$VERSION"'"/; s/(yonk-core = \{ path = "crates\/yonk-core", version = ")[^"]*"/${1}'"$VERSION"'"/' Cargo.toml
cargo update --workspace
perl -pi -e 's/^(\s*"version": ")[^"]*"/${1}'"$VERSION"'"/' server.json integrations/claude-plugin/.claude-plugin/plugin.json
perl -pi -e 's/^appVersion: .*/appVersion: "'"$VERSION"'"/' packaging/runner/helm/yonk-runner/Chart.yaml
grep -n "$VERSION" Cargo.toml
grep -n "\"version\": \"$VERSION\"" server.json integrations/claude-plugin/.claude-plugin/plugin.json
grep -n "^appVersion: \"$VERSION\"" packaging/runner/helm/yonk-runner/Chart.yaml
bash scripts/verify.sh
```

The first `grep` must print two lines (`version = ...` under
`[workspace.package]` and the `yonk-core = ...` dependency), the second three:
the MCP registry entry `server.json` (its own `version` and the `yonk-cli`
package's) and the Claude plugin manifest `plugin.json`. The tests in
`crates/yonk/tests/listings.rs` fail when either file lags the workspace
version. The third prints the runner Helm chart's `appVersion`, its default
image tag (`packaging/runner/tests/test-helm.sh` fails when it lags).

The Actions run from `main` and install their default `version`. Move the four
defaults, their examples and `README.md`'s Install section along
(`crates/yonk/tests/action_version.rs` fails when they differ):

```sh
OLD=$(sed -n 's/.*these install `\([^`]*\)`.*/\1/p' README.md)
perl -pi -e 's/\Q'"$OLD"'\E/'"$VERSION"'/g' README.md {setup-action,action,verify-action}/{action.yml,README.md} action/queue/action.yml
grep -n "default: \"$VERSION\"" {setup-action,action,action/queue,verify-action}/action.yml   # four lines
```

The last `grep` must print four lines. Tag and publish (step 3) as soon as the
bump is on public `main`: until the release exists, the Actions' install step
fails.

In `CHANGELOG.md`, put what "Unreleased" holds under a new heading
`## [<version>] - <date>` and add its link at the bottom.
`crates/yonk/tests/changelog_versions.rs` fails when the published version has
no such section.

Dry-run the crates.io packaging before
merging; `yonk` depends on the published `yonk-core`, so only `yonk-core` can
be fully verified before the first one is uploaded:

```sh
cargo publish --dry-run -p yonk-core
```

Commit, push and open a PR; merge it once CI is green:

```sh
git commit -am "chore: release v$VERSION"
git push -u origin "release/v$VERSION"
gh pr create --repo kaiserarg/yonk --fill --base main
```

## 3. Tag and push

Tag the merged commit on `main` (an annotated tag) and push only the tag:

```sh
git switch main && git pull --ff-only
grep -q "^version = \"$VERSION\"" Cargo.toml && echo "Cargo.toml is at $VERSION"
git tag -a "v$VERSION" -m "yonk v$VERSION"
git push origin "v$VERSION"
gh run watch --repo kaiserarg/yonk "$(gh run list --repo kaiserarg/yonk --workflow release.yml --limit 1 --json databaseId --jq '.[0].databaseId')"
```

Do not tag before the `grep` prints its line: the tag must point at a commit
whose `Cargo.toml` carries the same version, or the crates.io publish fails
after the GitHub Release already exists.

## 4. What the release workflow does

`.github/workflows/release.yml` runs on `push: tags: ['v*']`:

1. **Build** `yonk` in release mode on GitHub-hosted runners for six targets:

   | Target | Runner | Archive |
   | --- | --- | --- |
   | `x86_64-unknown-linux-gnu` | Ubuntu | `.tar.gz` |
   | `aarch64-unknown-linux-gnu` | Ubuntu, cross-compiled | `.tar.gz` |
   | `x86_64-apple-darwin` | macOS | `.tar.gz` |
   | `aarch64-apple-darwin` | macOS | `.tar.gz` |
   | `x86_64-pc-windows-msvc` | Windows | `.zip` |
   | `aarch64-pc-windows-msvc` | Windows, cross-compiled | `.zip` |

   Each archive holds the `yonk` binary (`yonk.exe` on Windows) and comes
   with its SHA-256 checksum.
2. **GitHub Release**: creates the release for the tag with `GITHUB_TOKEN` and
   attaches the archives and checksums.
3. **crates.io**: once the GitHub Release step succeeded, publishes
   `yonk-core`, then `yonk`, with `CARGO_REGISTRY_TOKEN` (skipped with a
   warning when the secret is missing). If the GitHub Release step fails,
   nothing reaches crates.io and the tag can still be moved (section 7).
   A release candidate (`v1.2.3-rc.1`) never publishes: the job runs
   `cargo package --workspace --locked` and stops there. Any other pre-release
   (`v1.2.3-beta.1`) is published; cargo installs one only when asked for it
   by version. A version already on crates.io is skipped, so a re-run finishes
   what a failed run left out.
4. **Homebrew** (stable tags only): `brew-audit` calls
   `.github/workflows/brew-audit.yml` with the release version, then
   `homebrew` pushes the formula to the tap with `HOMEBREW_TAP_TOKEN` (both
   skipped with a warning when the secret is missing). A failed audit skips the push.
   See section 6.
5. **npm**: once the GitHub Release step succeeded, the `npm` job stages
   the `yonk-cli` packages from the release archives (each checked against
   its `.sha256` sidecar) with `npm/scripts/stage.mjs`, and publishes the
   six `@yonk/<os>-<arch>` platform packages first and `yonk-cli` last,
   with npm provenance. It signs in without a token (section 1), and stops
   before the first publish when npm does not trust it for every package. The
   version comes from the tag (`v1.2.3` -> `1.2.3`). What it does depends on
   the tag:

   | Case | What the `npm` job does |
   | --- | --- |
   | Run in a fork | Ends green with a `::warning::` and publishes nothing. |
   | Release candidate (`v1.2.3-rc.1`, any tag containing `-rc`) | Dry run: stages every package and runs `npm publish --dry-run` on each; nothing reaches the registry. |
   | Other pre-release (`v1.2.3-beta.1`) | While npm's `latest` is itself a pre-release, or there is none: publishes under the dist-tag `latest`, so `npm install yonk-cli` gives the newest beta, and points `next` at it too if npm allows it (section 1). Once `latest` is a stable version: publishes under the dist-tag `next`, so `npm install yonk-cli` keeps resolving that one. |
   | Stable tag (`v1.2.3`) | Publishes under the dist-tag `latest`. |

   Every `npm publish`, the dry run included, passes `--tag` (`next` or
   `latest`): npm 11 refuses a pre-release version without one, and an rc
   must never become `latest`. For a beta the job asks npm once, before the first
   publish, where `latest` of the main package points
   (`npm/scripts/beta-dist-tag.mjs`); if npm can't be asked, it stops with
   nothing published, and can be re-run.
   A package version that is already on npm is skipped, so re-running the
   job for the same tag finishes the packages a failed run left out. If the
   GitHub Release step fails, nothing reaches npm.

   **yonk-node** (the napi addon, `crates/yonk-node`): the `node-build` job
   builds the addon for every platform package that `npm/yonk-node`
   lists (`linux-{x64,arm64}-{gnu,musl}`, `darwin-{x64,arm64}`,
   `win32-x64-msvc`; musl inside `rust:1-alpine`, linux-arm64-musl on the
   `ubuntu-24.04-arm` runner) and smoke-tests each one the runner can load.
   Once the GitHub Release step and every leg succeeded, `node-npm` stages the
   packages with `npm/scripts/stage-node.mjs` and publishes the seven
   `@yonk/node-<platform>` packages first and `yonk-node` last, with the
   same sign-in, provenance and modes as the table above. A missing addon
   fails the job before anything is published.
6. **setup-yonk action tag** (stable tags only): once the GitHub Release
   step succeeded, the `setup-action-tag` job force-moves the major tag
   (`v0` for `v0.x.y`) to the release commit with
   `setup-action/move-major-tag.sh`, so `setup-action@v0`
   follows the newest stable release. It is the only job with
   `contents: write` besides the release job. A tag that already points
   there is left alone, and a re-run of an older release never moves it back.
7. **Runner image**: once the GitHub Release step succeeded, the
   `runner-image` job builds `packaging/runner/Dockerfile` (target `release`)
   for linux/amd64 and linux/arm64 from the release's two linux-gnu archives
   (checked against their `.sha256` sidecars), pushes it to
   `ghcr.io/kaiserarg/yonk-runner` with `GITHUB_TOKEN`, then runs
   `yonk --version` in the image with no network. A stable tag pushes
   `<version>` and moves `latest`; a pre-release tag builds and tests the
   image but pushes nothing (`docker.yml` does the same for
   `ghcr.io/kaiserarg/yonk`). Needs no secret. The first
   push creates a private package: make it public once under the package's
   settings on GitHub (Packages > `yonk-runner` > Package settings > Change
   visibility).

The asset names must match the contract in
[`packaging/README.md`](../packaging/README.md#release-asset-contract), because
`install.sh` and the Homebrew formula download them by name:
`yonk-<target>.tar.gz` for the four Unix targets plus one `SHA256SUMS` file
covering every archive. Check the first release's asset list against that
table (step 5) before announcing it.

## 5. Verify the release

After the first stable release, change `setup-action@main` to `setup-action@v0`
in `setup-action/` and `crates/yonk/src/ci_init.rs`, and take the beta version
out of the install steps:
`git grep -n 0.0.1-beta.1 -- README.md docs llms.txt llms-full.txt`. The install
script, cargo and the actions skip pre-releases unless a version is named.

GitHub Release and archives (`sha256sum -c` on Linux; on macOS use the second
check command):

```sh
gh release view "v$VERSION" --repo kaiserarg/yonk
rm -rf "/tmp/yonk-v$VERSION" && gh release download "v$VERSION" --repo kaiserarg/yonk --dir "/tmp/yonk-v$VERSION"
ls "/tmp/yonk-v$VERSION"
(cd "/tmp/yonk-v$VERSION" && sha256sum -c SHA256SUMS)
(cd "/tmp/yonk-v$VERSION" && shasum -a 256 -c SHA256SUMS)
```

Build provenance of every archive and of the SBOM (`yonk.cdx.json`), signed by
the `release` job:

```sh
for f in "/tmp/yonk-v$VERSION"/yonk-*.tar.gz "/tmp/yonk-v$VERSION"/yonk-*.zip "/tmp/yonk-v$VERSION/yonk.cdx.json"; do gh attestation verify "$f" --repo kaiserarg/yonk || break; done
```

The install script, against the new release, into a scratch directory:

```sh
curl -fsSL https://raw.githubusercontent.com/kaiserarg/yonk/main/install.sh | YONK_VERSION="$VERSION" YONK_INSTALL_DIR="/tmp/yonk-install-$VERSION" sh
"/tmp/yonk-install-$VERSION/yonk" --version
```

crates.io (the index can take a minute to show a new version):

```sh
cargo search yonk --limit 2
cargo install yonk --version "$VERSION" --locked --root "/tmp/yonk-cargo-$VERSION"
"/tmp/yonk-cargo-$VERSION/bin/yonk" --version
```

npm (stable tags; a release candidate only ran a dry run):

```sh
npm view yonk-cli@"$VERSION" version
npx --yes yonk-cli@"$VERSION" --version
```

Each `--version` must print `yonk` followed by the version.

The docs are held to what people can install. Write down what this release has
with its binary (the one the install script gave above, on your machine), and
commit the file:

```sh
python3 scripts/released_commands.py "/tmp/yonk-install-$VERSION/yonk"
cargo test -p yonk --test suite released_commands::
```

The test fails on every `<!-- needs X -->` mark for a version that is now
published: remove the mark and the "from version X" next to it.

## 6. Homebrew

The formula template and renderer live in
[`packaging/homebrew/`](../packaging/homebrew/); see
[`packaging/README.md`](../packaging/README.md#homebrew-formula) for how they
work and the manual `brew audit` step.
`packaging/homebrew/publish-tap.sh` renders the formula from a release's
`SHA256SUMS`, commits it as `Formula/yonk.rb` ("yonk <version>") in a checkout
of the tap repo `kaiserarg/homebrew-yonk`, and pushes it with the token in
`HOMEBREW_TAP_TOKEN` (passed to git as an HTTP header, never in a URL, argv or
the log). It changes nothing when a checksum is missing or malformed, is a
no-op when the formula is already current, and never force-pushes.
`sh packaging/tests/test-publish-tap.sh` tests it offline against a local bare
repo.

### 6a. Automated: the `brew-audit` and `homebrew` jobs in `release.yml`

On a stable tag (no `-` in it), after the GitHub Release exists:

1. `brew-audit` calls the reusable `.github/workflows/brew-audit.yml`
   (`workflow_call`) with the release version. It downloads the release's
   `SHA256SUMS`, renders the formula and runs `brew audit --strict --online`,
   then `brew install` and `brew test` on it.
2. `homebrew` needs `brew-audit`, so it runs only when the audit passed. It
   downloads `SHA256SUMS`, clones the public tap and runs
   `packaging/homebrew/publish-tap.sh`, which commits `Formula/yonk.rb` and
   pushes it with `HOMEBREW_TAP_TOKEN` (section 1).

Without the secret the `homebrew-token` job prints a `::warning::` and both
jobs are skipped.

Pre-release tags (`v1.2.3-rc.1`) skip both jobs: the tap only tracks stable
releases. When the audit fails, the run fails and the tap is untouched: fix
the formula or the release assets, then re-run the failed jobs, or publish by
hand (6b).

### 6b. By hand

Without the `HOMEBREW_TAP_TOKEN` secret, or to re-publish after a failed run,
do it by hand after step 5, from the root of a `kaiserarg/yonk` checkout. The script
needs `HOMEBREW_TAP_TOKEN`; read it without echoing it:

```sh
gh release download "v$VERSION" --repo kaiserarg/yonk --pattern SHA256SUMS --output "/tmp/SHA256SUMS-$VERSION" --clobber
rm -rf /tmp/homebrew-yonk && git clone https://github.com/kaiserarg/homebrew-yonk /tmp/homebrew-yonk
printf 'Tap token: ' && stty -echo && read -r HOMEBREW_TAP_TOKEN && stty echo && echo && export HOMEBREW_TAP_TOKEN
packaging/homebrew/publish-tap.sh "$VERSION" "/tmp/SHA256SUMS-$VERSION" /tmp/homebrew-yonk
unset HOMEBREW_TAP_TOKEN
brew update && brew upgrade kaiserarg/yonk/yonk || brew install kaiserarg/yonk/yonk
yonk --version
```

`publish-tap.sh` refuses (exit 1) when a platform checksum is missing or
malformed, and leaves the tap untouched. Fix the release assets first. To
review the commit before pushing, run it with `YONK_TAP_NO_PUSH=1` first
(commits only, needs no token), inspect `git -C /tmp/homebrew-yonk show`, then
run it again with the token: it pushes the existing commit.

## 7. When something goes wrong

**The workflow failed before anything was published** (no GitHub Release, no
crates.io version): fix it on `main` through a PR, then move the tag to the
fixed commit:

```sh
git push origin ":refs/tags/v$VERSION"
git tag -d "v$VERSION"
git switch main && git pull --ff-only
git tag -a "v$VERSION" -m "yonk v$VERSION"
git push origin "v$VERSION"
```

**Something was published**: crates.io and npm versions are immutable, so do
not reuse the number. Yank or deprecate the bad version and release the next
patch version from step 2.

Yank from crates.io (existing lockfiles keep working; new resolves skip it):

```sh
cargo yank --version "$VERSION" yonk
cargo yank --version "$VERSION" yonk-core
```

Undo a yank:

```sh
cargo yank --version "$VERSION" --undo yonk
cargo yank --version "$VERSION" --undo yonk-core
```

Deprecate on npm (unpublishing is only allowed within 72 hours and blocks the
version number forever; deprecating is the normal path):

```sh
npm deprecate yonk-cli@"$VERSION" "yonk $VERSION is broken; upgrade to the next release"
```

Take the GitHub Release out of `releases/latest`, which `install.sh` uses by
default, by marking it a pre-release (or delete it; the tag stays):

```sh
gh release edit "v$VERSION" --repo kaiserarg/yonk --prerelease
gh release delete "v$VERSION" --repo kaiserarg/yonk --yes
```

Point the setup-yonk action's `v0` tag back at the previous good release
(the release workflow only ever moves it forward):

```sh
git fetch origin --tags
git push --force origin "v$PREVIOUS^{commit}:refs/tags/v0"
```

Roll the Homebrew tap back to the previous formula:

```sh
rm -rf /tmp/homebrew-yonk && git clone https://github.com/kaiserarg/homebrew-yonk /tmp/homebrew-yonk
git -C /tmp/homebrew-yonk revert --no-edit HEAD
git -C /tmp/homebrew-yonk push origin HEAD
```

## 8. Pre-release dry run (v0.0.1-rc.1)

Run this once before v0.1.0 to prove the release workflow end to end on a tag
nobody will install by accident. The tag contains a `-`, so the workflow marks
the GitHub Release as a pre-release and `releases/latest` (what `install.sh`
uses by default) ignores it. `main` stays at its current version: the bump
lives on a throwaway branch and only the tag points at it.

```sh
VERSION=0.0.1-rc.1
```

### 8.1 crates.io is not published

crates.io versions are permanent (they can only be yanked), so the `crates`
job never publishes a release candidate, whether or not `CARGO_REGISTRY_TOKEN`
is set. For `v0.0.1-rc.1` it runs `cargo package --workspace --locked`, which
packages and builds `yonk-core`, then `yonk` against it, and ends green with a
`::notice::`. A `-beta` tag does publish, to npm (dist-tag `latest` or
`next`, section 4) and crates.io only.

The `npm` job never publishes a release candidate either: for `v0.0.1-rc.1`
it stages every package and runs `npm publish --dry-run` on each, with the
dist-tag `next`, and ends green with a `::notice::`. It also asks npm whether it
trusts the workflow for each package, and prints a `::warning::` for each one
it does not (section 1).

PyPI, Homebrew, the AUR files, the `v0` action tag and both container images
follow the same rule: the `pypi` job checks the wheels without uploading them,
the images are built and run but not pushed, and the other jobs are skipped.
So the only public trace of a release candidate is its GitHub pre-release and
the build provenance GitHub records for its files
(`cargo test -p yonk --test release_prerelease`).

### 8.2 Local checks (no network writes)

From a clean checkout of `main`. These were run when this section was written
(cargo 1.97, Node 22): both crates package and build, and the npm staging
produces correct packages at an rc version.

```sh
git switch main && git pull --ff-only
cargo package --workspace --locked          # packages and builds yonk-core, then yonk against it
cargo publish --dry-run -p yonk-core
node --test npm/test/*.test.mjs
cargo build -p yonk
rm -rf /tmp/yonk-npm-dry && node npm/scripts/stage.mjs --version "$VERSION" --out /tmp/yonk-npm-dry x86_64-unknown-linux-gnu=target/debug/yonk
for d in /tmp/yonk-npm-dry/*/; do (cd "$d" && npm pack --dry-run); done
```

`cargo package --workspace` (cargo 1.90+) verifies `yonk` against the packaged
`yonk-core`, which the single-crate `cargo publish --dry-run -p yonk` cannot do
before `yonk-core` is on crates.io. Each `npm pack` must list 3 files
(`package.json`, `README.md`, and `bin/yonk` or `bin/yonk.js`) at version
`0.0.1-rc.1`.

### 8.3 Bump on a throwaway branch, tag it, push the tag

```sh
git switch -c "release/v$VERSION" main
perl -pi -e 's/^version = "[^"]*"/version = "'"$VERSION"'"/; s/(yonk-core = \{ path = "crates\/yonk-core", version = ")[^"]*"/${1}'"$VERSION"'"/' Cargo.toml
cargo update --workspace
perl -pi -e 's/^(\s*"version": ")[^"]*"/${1}'"$VERSION"'"/' server.json integrations/claude-plugin/.claude-plugin/plugin.json
perl -pi -e 's/^appVersion: .*/appVersion: "'"$VERSION"'"/' packaging/runner/helm/yonk-runner/Chart.yaml
grep -n "$VERSION" Cargo.toml            # two lines, as in section 2
grep -n "\"version\": \"$VERSION\"" server.json integrations/claude-plugin/.claude-plugin/plugin.json   # three lines
grep -n "^appVersion: \"$VERSION\"" packaging/runner/helm/yonk-runner/Chart.yaml   # one line
cargo run -q -p yonk -- --version        # yonk 0.0.1-rc.1
cargo package --workspace --locked
bash scripts/verify.sh
git commit -am "chore: release v$VERSION (dry run, not for main)"
git push -u origin "release/v$VERSION"   # do not open a PR; this branch never merges
git tag -a "v$VERSION" -m "yonk v$VERSION (release dry run)"
git push origin "v$VERSION"
gh run watch --repo kaiserarg/yonk "$(gh run list --repo kaiserarg/yonk --workflow release.yml --limit 1 --json databaseId --jq '.[0].databaseId')"
```

The workflow runs from the tag's commit, so the branch does not have to be on
`main`.

### 8.4 What to verify

1. **Jobs.** `check tag matches Cargo.toml` passes; all six `build (...)`
   jobs pass (watch `aarch64-unknown-linux-gnu`, the only cross-compile, and
   the two Windows zips); `GitHub Release` passes;
   `publish to crates.io` passes with the pre-release notice and publishes
   nothing (8.1); `publish to npm` passes with the release-candidate notice
   and seven `npm publish ... --tag next --dry-run` runs, platform packages
   first and `yonk-cli` last, and
   publishes nothing (8.1); `publish the runner image` passes with the
   pre-release notice and its smoke test prints `yonk 0.0.1-rc.1`.
2. **Release page.** It is marked *Pre-release*, titled `Yonk v0.0.1-rc.1`,
   and has exactly 14 assets: six archives (`yonk-<target>.tar.gz` for the
   four Unix targets, `yonk-<target>.zip` for Windows x64 and ARM64), one
   `.sha256` sidecar per archive, `SHA256SUMS` with six lines, and the SBOM
   `yonk.cdx.json`. The provenance check in section 5 passes for each archive
   and the SBOM.

   ```sh
   gh release view "v$VERSION" --repo kaiserarg/yonk --json isPrerelease,name,assets --jq '.isPrerelease, .name, (.assets | length), .assets[].name'
   rm -rf "/tmp/yonk-v$VERSION" && gh release download "v$VERSION" --repo kaiserarg/yonk --dir "/tmp/yonk-v$VERSION"
   (cd "/tmp/yonk-v$VERSION" && sha256sum -c SHA256SUMS && wc -l < SHA256SUMS)
   for f in "/tmp/yonk-v$VERSION"/*.tar.gz; do tar -tzf "$f"; done   # each prints just: yonk
   unzip -l "/tmp/yonk-v$VERSION/yonk-x86_64-pc-windows-msvc.zip"     # yonk.exe at the root
   ```

3. **Binaries.** On each machine you have, the archive for it runs and prints
   `yonk 0.0.1-rc.1`. At least Linux x86_64 and one macOS; `file` shows the
   right architecture for the rest:

   ```sh
   mkdir -p /tmp/yonk-rc-bin && for f in "/tmp/yonk-v$VERSION"/*.tar.gz; do t=$(basename "$f" .tar.gz); mkdir -p "/tmp/yonk-rc-bin/$t" && tar -xzf "$f" -C "/tmp/yonk-rc-bin/$t" && file "/tmp/yonk-rc-bin/$t/yonk"; done
   ```

4. **install.sh** with an explicit version (the default `latest` must not see
   the pre-release):

   ```sh
   curl -fsSL https://raw.githubusercontent.com/kaiserarg/yonk/main/install.sh | YONK_VERSION="$VERSION" YONK_INSTALL_DIR="/tmp/yonk-install-$VERSION" sh
   "/tmp/yonk-install-$VERSION/yonk" --version
   ```

5. **crates.io and npm** have no `0.0.1-rc.1` (8.1); `npm view` must fail
   with `E404`. No container image was pushed:

   ```sh
   cargo search yonk --limit 2
   npm view yonk-cli@"$VERSION" version
   docker manifest inspect "ghcr.io/kaiserarg/yonk-runner:$VERSION"   # must fail
   docker manifest inspect "ghcr.io/kaiserarg/yonk:$VERSION"          # must fail
   ```

6. **Homebrew formula renders** from the real `SHA256SUMS` (do not push it to
   the tap):

   ```sh
   packaging/homebrew/render-formula.sh "$VERSION" "/tmp/yonk-v$VERSION/SHA256SUMS" > "/tmp/yonk-$VERSION.rb" && grep -c sha256 "/tmp/yonk-$VERSION.rb"
   ```

### 8.5 Clean up

Remove the GitHub Release, the tag and the branch. Never reuse `0.0.1-rc.1`.

```sh
gh release delete "v$VERSION" --repo kaiserarg/yonk --yes --cleanup-tag
git tag -d "v$VERSION"
git push origin --delete "release/v$VERSION"
git switch main && git branch -D "release/v$VERSION"
```

If a job failed, fix it on `main` through a PR, then repeat from 8.3 with the
next rc number (`0.0.1-rc.2`). Moving the tag (section 7) is fine only when
nothing reached crates.io.
