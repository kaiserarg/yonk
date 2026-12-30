# Packaging: install script, Homebrew, Docker, PyPI and cargo-binstall

One-line installs:

```sh
curl -fsSL https://raw.githubusercontent.com/kaiserarg/yonk/main/install.sh | sh
yonk setup
docker run --rm -v "$PWD:/repo" ghcr.io/kaiserarg/yonk --version
```

Homebrew and PyPI are prepared but not published yet. Once the tap repo
`kaiserarg/homebrew-yonk` has a formula, the Homebrew install is
`brew install kaiserarg/yonk/yonk`.

## Release asset contract

`install.sh` and the formula both read the assets of a GitHub Release tagged
`v<version>`. The release workflow must attach:

| Asset | Contents |
| --- | --- |
| `yonk-x86_64-unknown-linux-gnu.tar.gz` | `yonk` binary at the archive root |
| `yonk-aarch64-unknown-linux-gnu.tar.gz` | same |
| `yonk-x86_64-apple-darwin.tar.gz` | same |
| `yonk-aarch64-apple-darwin.tar.gz` | same |
| `yonk-x86_64-pc-windows-msvc.zip` | `yonk.exe` at the archive root |
| `yonk-aarch64-pc-windows-msvc.zip` | same (Windows ARM64) |
| `SHA256SUMS` | `sha256sum` output for every archive (`<hex>  <file>`) |

Every archive holds three files at its root: the program, `LICENSE` and
`THIRD_PARTY_LICENSES.txt`, the licences of the crates linked into it
(`.github/scripts/third_party_licences.py`). The npm packages and the wheels
(in `.dist-info/licenses/`) carry the same two files, and the images have them
in `/usr/share/doc/yonk/`.

Asset names carry no version, so `releases/latest/download/<asset>` always
points at the newest release. `.github/workflows/release.yml` builds exactly
these names (it also attaches a `<asset>.sha256` sidecar per archive, which
nothing here reads, and the SBOM `yonk.cdx.json`); `cargo test -p yonk --test packaging` fails if the
workflow, `install.sh`, the formula template or this table drift apart. Windows is served by npm (`yonk-cli`), the zip,
`install.ps1` and the Scoop and winget manifests (see [Windows](#windows));
`cargo test -p yonk --test packaging_windows` checks those against this table. `install.sh` also accepts the binary one directory deep
(`yonk-<target>/yonk`).

## install.sh

POSIX `sh`. Detects OS/arch (`uname`), downloads the matching archive and
`SHA256SUMS` (curl, else wget), verifies the checksum (`sha256sum` or
`shasum -a 256`) and refuses to install on a mismatch or a missing entry, then
installs `yonk` to `~/.local/bin` atomically (copy, then rename).

| Variable | Default | Meaning |
| --- | --- | --- |
| `YONK_VERSION` | `latest` | `0.1.0` or `v0.1.0` |
| `YONK_INSTALL_DIR` | `$HOME/.local/bin` | install directory |
| `YONK_DOWNLOAD_URL` | GitHub Releases | base URL or local directory of assets |
| `YONK_TARGET` | detected | Rust target triple |

## Homebrew formula

`homebrew/yonk.rb.in` is the template; `homebrew/render-formula.sh` fills it
from a release:

```sh
packaging/homebrew/render-formula.sh v0.1.0 SHA256SUMS > Formula/yonk.rb
```

It fails, writing nothing, when any platform checksum is missing or malformed.

`homebrew/publish-tap.sh` renders it into a checkout of the tap repo
`kaiserarg/homebrew-yonk`, commits `Formula/yonk.rb` and pushes with the token
in `HOMEBREW_TAP_TOKEN`:

```sh
HOMEBREW_TAP_TOKEN=... packaging/homebrew/publish-tap.sh v0.1.0 SHA256SUMS path/to/homebrew-yonk
```

A refused render leaves the tap untouched; an unchanged formula makes no
commit; it never force-pushes. `YONK_TAP_NO_PUSH=1` commits without pushing,
`YONK_TAP_REMOTE` and `YONK_TAP_BRANCH` override the push target. The
`homebrew` job of `release.yml` runs it on stable tags, after the `brew-audit`
job passes; see
[`docs/RELEASING.md`](../docs/RELEASING.md#6a-automated-the-brew-audit-and-homebrew-jobs-in-releaseyml).

## Docker image

`ghcr.io/kaiserarg/yonk` holds the release binary plus `git`, for CI jobs and
sandboxes that start from containers. The entrypoint is `yonk` and the working
directory `/repo`, so mount the repository there:

```sh
docker run --rm -v "$PWD:/repo" ghcr.io/kaiserarg/yonk merge --help
docker run --rm -v "$PWD:/repo" ghcr.io/kaiserarg/yonk:0.1.0 merge ...
docker run --rm -v "$PWD:/repo" --entrypoint git ghcr.io/kaiserarg/yonk log -1
```

Add `--user "$(id -u):$(id -g)"` to keep files written into the mount owned
by you rather than root. The image trusts every directory for git
(`safe.directory '*'`), since the mount belongs to the host user.

`docker/Dockerfile` does not compile Yonk: it downloads
`yonk-x86_64-unknown-linux-gnu.tar.gz` or `yonk-aarch64-unknown-linux-gnu.tar.gz`
(by `TARGETARCH`) and `SHA256SUMS` from the release in the table above, and
refuses to build on a checksum mismatch or a missing entry. The binaries link
glibc, so the base is `debian:bookworm-slim`. Build arguments: `YONK_VERSION`
(`latest`, `0.1.0` or `v0.1.0`) and `YONK_DOWNLOAD_URL` (another base URL;
`file:///ctx` reads the assets from the build context):

```sh
docker build --build-arg YONK_VERSION=0.1.0 -f packaging/docker/Dockerfile packaging/docker
```

`.github/workflows/docker.yml` publishes it. After the Release workflow
succeeds (or a release is published by hand, or on `workflow_dispatch` with a
version) it builds `linux/amd64` and `linux/arm64` and pushes the `<version>`
and `latest` tags; a prerelease is built and tested but not pushed. On pull
requests it builds the amd64 image from a freshly compiled binary staged under
the release asset name and runs `yonk --version` in it, without pushing.
`cargo test -p yonk --test packaging_docker` checks that the Dockerfile only
downloads assets from the table above and that the workflow keeps both jobs.

## Windows

```powershell
irm https://raw.githubusercontent.com/kaiserarg/yonk/main/install.ps1 | iex
```

`install.ps1` (Windows PowerShell 5.1 or PowerShell 7) downloads
`yonk-x86_64-pc-windows-msvc.zip` and `SHA256SUMS`, verifies the checksum with
`Get-FileHash` and refuses to install on a mismatch or a missing entry,
installs `yonk.exe` to `%LOCALAPPDATA%\yonk\bin` (copy, then rename) and adds
that directory to the user `PATH` and the current session. It throws instead
of calling `exit`, so a failure under `iex` leaves the shell open. Variables:
`YONK_VERSION`, `YONK_INSTALL_DIR`, `YONK_DOWNLOAD_URL` (base URL or local
directory), `YONK_TARGET` as for `install.sh`, plus `YONK_NO_MODIFY_PATH=1`.

`scoop/yonk.json` and `winget/*.yaml` are templates (`@VERSION@`,
`@SHA256_X86_64_PC_WINDOWS_MSVC@`, and for Scoop's `arm64` architecture
`@SHA256_AARCH64_PC_WINDOWS_MSVC@`) filled from a release like the formula:

```sh
packaging/scoop/render-manifest.sh v0.1.0 SHA256SUMS > bucket/yonk.json
packaging/winget/render-manifests.sh v0.1.0 SHA256SUMS manifests/k/kaiserarg/yonk/0.1.0
```

Both fail, writing nothing, when a zip's checksum is missing or malformed
(Scoop needs both the x64 and the ARM64 zip; winget lists x64 only).
The Scoop manifest also carries `checkver`/`autoupdate` (hash read from
`SHA256SUMS`), so a bucket can update itself. Publishing to a Scoop bucket or
a winget-pkgs PR is not automated yet.

`cargo test -p yonk --test packaging_windows` parses the templates and the
rendered output and checks their URLs and hash fields against the table above;
its `install_ps1_smoke` test runs `install.ps1` against a local release zip
and then `yonk --version` (on `pwsh` or `powershell` when found;
`YONK_REQUIRE_PWSH=1` makes a missing PowerShell a failure).
A `windows-latest` CI job that runs it is not wired up yet.

## PyPI (`uvx yonk-cli`, `pipx install yonk-cli`; not published yet)

`pypi/pyproject.toml` builds the PyPI package `yonk-cli` with maturin
`bindings = "bin"`. The name matches npm; `yonk` on PyPI is an unrelated
project. Each wheel holds the `yonk` binary for one platform, so `pipx install
yonk-cli` puts `yonk` on `PATH`, and a small `yonk-cli` launcher for the
`yonk` next to it, because `uvx yonk-cli` runs the executable named like the
package (feature `pypi-alias`, which no other channel builds). The version is read from the workspace `Cargo.toml` (it is `dynamic`
in `pyproject.toml`), so the wheel always matches the crate, npm and the
GitHub Release.

```sh
cd packaging/pypi
maturin build --release --locked --out ../../dist   # a wheel for this machine
maturin sdist --out ../../dist                      # source distribution
```

`release.yml` holds the PyPI jobs: `pypi-wheels` builds the wheels for the
same five targets as the binaries (manylinux on Linux), and `pypi` uploads
them with `twine` only when the `PYPI_API_TOKEN` secret is set; without it the
job warns and skips.

## cargo-binstall

`crates/yonk/Cargo.toml` carries `[package.metadata.binstall]`: `cargo
binstall yonk` downloads `yonk-<target>.tar.gz` (Windows: `.zip`) from the
release tagged `v<version>`, the same assets `install.sh` reads, instead of
compiling.

## Install smoke test

`packaging/tests/smoke-install.sh` installs `yonk` through all six channels
from local artifacts only (a fake release directory, staged npm tarballs, a
local wheel, a file:// Homebrew formula in a throwaway tap, and cargo-binstall
against a local HTTPS server with a throwaway CA) and checks that every
installed binary prints `yonk <workspace version>`:

```sh
cargo build --release -p yonk
YONK_BIN=target/release/yonk bash packaging/tests/smoke-install.sh
```

Channels whose tool is missing are skipped, unless `YONK_SMOKE_REQUIRE=1`.
`.github/workflows/install-smoke.yml` runs it with every tool installed
(`YONK_SMOKE_REQUIRE=1`). Every CI run also runs `cargo test -p yonk --test
install_channels`, which runs the curl and npm channels and checks the PyPI
and binstall metadata against `release.yml`.

## Tests

`sh packaging/tests/test-install.sh` builds a fake release directory and checks
install.sh (each target, detection, nested archive, checksum mismatch, missing
checksum, missing `SHA256SUMS`, unknown target, default directory) and the
formula renderer (filled URLs and checksums, `ruby -c`, refusal on missing
checksums), and `audit-formula.sh` against a stubbed `brew`. `cargo test -p yonk --test packaging`
runs it, plus `sh packaging/tests/test-publish-tap.sh` (publish-tap.sh against
a local bare tap: commit and push, no-op re-run, refusal on a missing checksum
or token, no-push mode, no force-push over a moved tap), plus `shellcheck -s sh` on all six scripts when shellcheck is on `PATH` (it is on GitHub's Ubuntu
runners).

### brew audit

`homebrew/audit-formula.sh` renders the formula into a throwaway local tap and
runs `brew audit --strict` on it (the tap is removed afterwards):

```sh
packaging/homebrew/audit-formula.sh                  # template, placeholder checksums
YONK_AUDIT_ONLINE=1 YONK_AUDIT_INSTALL=1 \
  packaging/homebrew/audit-formula.sh 0.1.0 SHA256SUMS   # a real release: + --online, install, test
```

`.github/workflows/brew-audit.yml` runs it on Linuxbrew: the template on every
PR or push that touches `packaging/homebrew/`, and a real release when started
by hand with a `version` or called (`workflow_call`) from the release workflow
before it pushes to the tap. `test-install.sh` covers the script itself with a
stubbed `brew`. Brew refuses to run as root; in a root sandbox, run the script
as an unprivileged user.

The template follows the strict rules that do not need brew to check: `desc`
under 80 characters with no leading article, no product name and no trailing
period; SPDX `license`; HTTPS `url` with `sha256` per platform in
`on_macos`/`on_linux` + `on_arm`/`on_intel` blocks; a `test do` block; and
the rendered output parses with `ruby -c`.
