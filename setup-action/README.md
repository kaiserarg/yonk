# setup-yonk: install Yonk in any workflow in one step

A composite GitHub Action that puts the [Yonk](../README.md) semantic merge
driver on `PATH` in CI pipelines and agent runners (Codex cloud, Copilot coding
agent workflows, plain GitHub Actions jobs).

```yaml
steps:
  - uses: actions/checkout@v4
  - uses: kaiserarg/yonk/setup-action@main
    with:
      setup-driver: true   # also run `yonk setup` in this repository
  - run: yonk --version
```

What it does:

1. Picks the release asset for the runner: `yonk-<target>.tar.gz` on Linux and
   macOS (X64 and ARM64), `yonk-<target>.zip` on Windows X64 and ARM64
   (`windows-11-arm`). A release that predates the Windows ARM64 build gets
   the x64 zip there, which Windows on ARM runs under emulation.
2. Downloads it and the release's `SHA256SUMS`, and refuses to install when the
   checksum is missing or does not match.
3. Installs the binary under the runner tool cache, caches it with
   `actions/cache` (key: version and target), and adds it to `PATH`.
4. Prints `yonk --version`, and runs `yonk setup` when `setup-driver` is `true`.

`latest` is resolved from the `releases/latest` redirect, so the action makes
no GitHub API calls and needs no token. It finds stable releases only; while
Yonk has only betas, name one.

## Inputs

| Input | Default | Meaning |
| --- | --- | --- |
| `version` | `0.0.1-beta.1` | Version to install, e.g. `0.0.1-beta.1` or `v0.0.1-beta.1`. `latest` means the newest stable release (betas are skipped). |
| `setup-driver` | `false` | When `true`, run `yonk setup` in the job's working directory, which must be a git checkout. It registers the `merge.yonk` driver in the repo's git config and writes the Yonk block to `.gitattributes`. |
| `cache` | `true` | When `true`, cache the verified binary with `actions/cache`. Set `false` to always download. |
| `download-url` | (empty) | Base URL or local directory holding the release assets (`yonk-<target>.tar.gz` or `.zip`, and `SHA256SUMS`). Overrides `version` and turns the cache off. For mirrors, air-gapped runners and testing. |

## Outputs

| Output | Meaning |
| --- | --- |
| `version` | Installed version, as printed by `yonk --version` (e.g. `0.1.0`). |
| `path` | Absolute path of the `yonk` binary. |
| `cache-hit` | `true` when the binary came from the cache. |

## Examples

Pin a version and merge with Yonk in CI:

```yaml
- uses: kaiserarg/yonk/setup-action@main
  with:
    version: 0.0.1-beta.1
    setup-driver: true
- run: git merge --no-edit origin/feature   # entity-level merges via yonk
```

Install from a mirror:

```yaml
- uses: kaiserarg/yonk/setup-action@main
  with:
    download-url: https://mirror.example.com/yonk/v0.0.1-beta.1
```

## Versioning

Use `@main` until Yonk's first stable release. From then on, `@v0` is a moving
tag that points at the newest stable `v0.x.y` release, so it picks up fixes to
the action without breaking changes. The `setup-action-tag` job of
`.github/workflows/release.yml` moves it with
[`move-major-tag.sh`](move-major-tag.sh) after each stable release;
pre-releases (`v0.2.0-rc.1`) and re-runs of older releases never move it. You
can also pin a release tag or a commit SHA, which your policy may require. The
`version` input, not the action ref, decides which Yonk binary is installed.

## Testing

`.github/workflows/setup-action-test.yml` builds Yonk on Ubuntu, macOS and
Windows, packs it per the release asset contract, runs this action against
those local assets, and checks `yonk --version`, `yonk setup` and that a
tampered checksum fails the action. Once a release exists it also installs the
real `latest` release. `cargo test -p yonk --test setup_action` checks that
every input is documented here and runs `setup-yonk.sh` against a fake release.
