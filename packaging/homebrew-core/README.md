# Draft homebrew-core formula

`yonk.rb` here is the formula to submit to
[Homebrew/homebrew-core](https://github.com/Homebrew/homebrew-core) so that
`brew install yonk` works without the tap. Unlike the tap formula
(`packaging/homebrew/yonk.rb.in`, which installs prebuilt release binaries),
homebrew-core builds from source and ships its own bottles, so this one
downloads the tag's source tarball, `depends_on "rust" => :build` and runs
`cargo install *std_cargo_args(path: "crates/yonk")`. Its `test do` block
merges a tiny Python fixture with `yonk merge` (both sides' edits must land)
and checks `yonk --version`.

The tap stays the install path until homebrew-core accepts the formula.

## Notability bar (check before submitting)

From Homebrew's [Acceptable Formulae](https://docs.brew.sh/Acceptable-Formulae)
page; re-read it before submitting, the numbers change:

- **A stable, tagged release.** No formula for unreleased or prerelease-only
  software; `url` must point at a tag, not a branch.
- **Notability.** For a GitHub project: at least 30 forks, 30 watchers and
  75 stars. A **self-submitted** formula (Brad opening the PR for his own
  project) needs three times that: 90 forks, 90 watchers, 225 stars.
  `brew audit --new` enforces this and also rejects repositories younger
  than 30 days.
- **Builds from source** on current macOS (arm64 and Intel) and Linux, with
  no network access during the build beyond the declared resources (cargo
  fetching crates is allowed for Rust formulae via `std_cargo_args`).
- **A meaningful `test do`**: more than `--version`. Ours runs a merge.
- **Open source license** recognised by SPDX (`Apache-2.0`).
- No vendored binaries, no self-update mechanism, and no `caveats` that only
  advertise usage (which is why `yonk setup` is not in a caveat here).

## Submission steps

1. Cut the release: tag `v<version>`, let `.github/workflows/release.yml`
   publish it. The formula's version must equal `[workspace.package]` version
   in `Cargo.toml` (`cargo test -p yonk --test packaging_hbcore` checks it).
2. Fill the tarball checksum:

   ```sh
   packaging/homebrew-core/update.sh            # version from Cargo.toml; downloads the tag tarball
   # or offline: packaging/homebrew-core/update.sh <version> yonk-<version>.tar.gz
   ```

   Until then `sha256` is a placeholder of zeros and `brew install` refuses it.
3. Try it locally on macOS (and Linux if you can):

   ```sh
   brew tap --force homebrew/core
   cp packaging/homebrew-core/yonk.rb "$(brew --repository homebrew/core)/Formula/y/yonk.rb"
   HOMEBREW_NO_INSTALL_FROM_API=1 brew install --build-from-source --verbose yonk
   brew test yonk
   brew audit --new --strict --online yonk
   brew style yonk
   ```

4. Fork Homebrew/homebrew-core, add `Formula/y/yonk.rb` on a branch, commit it
   as `yonk <version> (new formula)` and open the PR, filling in the PR
   template's checklist (the commands in step 3). Homebrew CI builds the
   bottles; answer review there.
5. After it merges: point the README's install line at `brew install yonk`,
   keep the tap for a while for existing users, and let Homebrew's autobump
   (or `brew bump-formula-pr --url=... yonk`) handle later versions. Keep this
   file in step with what was merged, or delete it then.
