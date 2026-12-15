# Self-hosted Yonk runner

Run `yonk ci` on your own machines, with no data leaving them. The runner is a
thin wrapper around the `yonk` binary: `yonk-runner` runs `yonk ci` inside a
git checkout, once or on an interval. Every deployment option below starts with
networking switched off; open it only towards an internal host your `yonk ci`
config needs.

`yonk ci` itself (config, the claim/env/verify/queue/merge chain) is built in
bead `yonk-mub.1`; this directory only packages it. Until your `yonk` binary
ships `yonk ci`, `yonk-runner --check` fails with a clear message.

| File | What it is |
| --- | --- |
| `yonk-runner` | POSIX `sh` entrypoint: preflight, then `yonk ci` once or in a loop |
| `Dockerfile` (+ `Dockerfile.dockerignore`) | container image: `yonk` + `yonk-runner`, non-root (uid 10001), `tini` as PID 1 |
| `docker-compose.yml` | Compose example, `network_mode: none`, read-only root |
| `kubernetes.yaml` | Deployment + deny-all NetworkPolicy |
| `yonk-runner.service`, `env.example` | systemd unit with `IPAddressDeny=any`, and its settings file |
| `install-runner.sh` | bare-metal / VM install of the binary, runner, unit and settings |

## Settings

| Variable | Default | Meaning |
| --- | --- | --- |
| `YONK_REPO` | current directory (`/work` in the image) | git checkout the runner works in |
| `YONK_CI_ARGS` | empty | arguments for `yonk ci`, split on whitespace |
| `YONK_RUNNER_INTERVAL` | `0` (image), `60` (unit, compose) | seconds between runs; `0` runs once and exits with `yonk ci`'s exit code |
| `YONK_BIN` | `yonk` on `PATH` | the yonk binary |

`yonk-runner -- <args>` passes explicit `yonk ci` arguments instead of
`YONK_CI_ARGS`. `yonk-runner --check` only checks the binary, `yonk ci` and the
repository. In loop mode a failing run is logged and the next one still runs;
`SIGTERM` stops the runner with exit 0. Preflight failures exit 2.

## Container

Each release publishes the image as `ghcr.io/kaiserarg/yonk-runner:<version>`
(linux/amd64 and linux/arm64, built from that release's binaries; `latest`
follows stable releases only). Mirror it into your internal registry, or build
it yourself:

```sh
docker pull ghcr.io/kaiserarg/yonk-runner:<version>
docker build -f packaging/runner/Dockerfile -t yonk-runner .     # from the repo root
docker run --rm --network none -v "$PWD:/work" yonk-runner        # one `yonk ci` run here
docker run -d --network none -e YONK_RUNNER_INTERVAL=60 -v /srv/checkout:/work yonk-runner
```

The default target builds `yonk` from this source tree (`rust:1-bookworm`,
`--build-arg CARGO_BUILD_JOBS=2` to cap parallelism). To package a binary you
already have (Linux, glibc 2.36 or newer), put it at
`packaging/runner/dist/yonk` (git-ignored) and build `--target prebuilt`.
The `release` target is what `.github/workflows/release.yml` publishes: it
takes one binary per platform from `packaging/runner/dist/linux-<arch>/yonk`
(`amd64`, `arm64`). Push the image to your internal registry for Kubernetes.

The mounted checkout must be writable by uid 10001; the image trusts any
mounted repository (`safe.directory '*'`).

## Docker Compose

```sh
YONK_REPO_PATH=/srv/checkout docker compose -f packaging/runner/docker-compose.yml up -d
```

## Kubernetes

Create a `yonk-repo` PersistentVolumeClaim holding the checkout, set the image
in `kubernetes.yaml` to your registry, then `kubectl apply -n yonk -f
packaging/runner/kubernetes.yaml`. The NetworkPolicy blocks all ingress and
egress for the runner pod (your CNI must enforce NetworkPolicy).

### Helm

`helm/yonk-runner` is a chart for the same Deployment and NetworkPolicy. Its
defaults render what `kubernetes.yaml` does, with the image
`ghcr.io/kaiserarg/yonk-runner:<appVersion>`:

```sh
helm install yonk-runner packaging/runner/helm/yonk-runner -n yonk --create-namespace \
  --set image.repository=registry.example.internal/yonk-runner   # your mirror, if any
```

| Value | Default | Meaning |
| --- | --- | --- |
| `image.repository`, `image.tag`, `image.pullPolicy` | `ghcr.io/kaiserarg/yonk-runner`, the chart's `appVersion`, `IfNotPresent` | runner image |
| `imagePullSecrets` | `[]` | pull secrets for a private registry |
| `runner.interval` | `60` | `YONK_RUNNER_INTERVAL` (keep it above 0 in a Deployment) |
| `runner.ciArgs` | `""` | `YONK_CI_ARGS` |
| `runner.extraEnv` | `[]` | more container env entries |
| `repo.existingClaim` | `yonk-repo` | PVC with the checkout, mounted at `/work` (required) |
| `networkPolicy.enabled` | `true` | deny all ingress and egress for the pod |
| `networkPolicy.egress` | `[]` | egress rules to allow, e.g. an internal git server |
| `resources`, `nodeSelector`, `tolerations`, `affinity`, `podAnnotations`, `podLabels` | empty | the usual pod placement and metadata |

The pod security settings (uid 10001, read-only root filesystem, no
capabilities, no service account token) and `replicas: 1` are fixed.

## Bare metal or VM (systemd)

```sh
cargo build --release --locked -p yonk        # or a release binary
sudo sh packaging/runner/install-runner.sh target/release/yonk
sudoedit /etc/yonk-runner/env                 # YONK_REPO, YONK_CI_ARGS
sudo systemctl daemon-reload && sudo systemctl enable --now yonk-runner
journalctl -u yonk-runner -f
```

`install-runner.sh` installs `yonk` and `yonk-runner` to `$PREFIX/bin`
(default `/usr/local`), the unit (rewritten for `$PREFIX`), and
`/etc/yonk-runner/env` unless one exists; it creates the `yonk` system user and
never downloads anything or starts the service. `DESTDIR=<root>` stages
everything under a root instead (for packagers; skips the user).

The unit runs as `yonk` with `ProtectSystem=strict`, so only
`/var/lib/yonk-runner` is writable: keep the checkout there (the default
`YONK_REPO=/var/lib/yonk-runner/repo`) or add `ReadWritePaths=` in a drop-in
(`systemctl edit yonk-runner`). The same drop-in replaces `IPAddressDeny=any`
with `IPAddressAllow=<internal host>` and widens `RestrictAddressFamilies` if
`yonk ci` must reach, say, an internal git server.

## Tests

`sh packaging/runner/tests/test-runner.sh` checks `yonk-runner` against a stub
`yonk` (args, exit codes, preflight errors, loop and `SIGTERM`),
`install-runner.sh` into a staging root, and the static files: Dockerfile
contract, YAML parse of the Compose and Kubernetes files (PyYAML), `shellcheck`
and `systemd-analyze verify` when installed. `sh packaging/runner/tests/test-helm.sh`
checks the Helm chart: always its metadata, values and security settings; with
`helm` on PATH also `helm lint --strict` and `helm template`, whose default
output must match `kubernetes.yaml` (`cargo test -p yonk --test
runner_packaging` runs both). `cargo test -p yonk --test
runner_packaging` runs it. `YONK_TEST_DOCKER=1` adds a real image build.
`.github/workflows/runner-image.yml` builds and smoke-tests the image offline
and runs the systemd install as root on every change to this directory or the
crates.
