# syntax=docker/dockerfile:1
# Self-hosted Yonk runner image: the `yonk` binary plus `yonk-runner`, which
# runs `yonk ci` in a git checkout mounted at /work. Build from the repo root:
#
#   docker build -f packaging/runner/Dockerfile -t yonk-runner .
#
# Targets:
#   runtime (default)  builds yonk from this source tree (rust:1-bookworm)
#   prebuilt           copies a Linux yonk binary you built or downloaded
#                      yourself from packaging/runner/dist/yonk (glibc 2.36+):
#                      docker build -f packaging/runner/Dockerfile --target prebuilt -t yonk-runner .
#   release            what release.yml publishes as ghcr.io/kaiserarg/yonk-runner:
#                      the release's linux-gnu binaries, picked per platform
#
# The image needs no network at run time; run it with `--network none`.

ARG RUST_IMAGE=rust:1-bookworm
ARG BASE_IMAGE=debian:bookworm-slim

FROM ${RUST_IMAGE} AS builder
# Optional: cap build parallelism on shared machines (--build-arg CARGO_BUILD_JOBS=2).
ARG CARGO_BUILD_JOBS
WORKDIR /src
COPY Cargo.toml Cargo.lock README.md ./
COPY crates ./crates
RUN if [ -z "${CARGO_BUILD_JOBS:-}" ]; then unset CARGO_BUILD_JOBS; fi \
    && cargo build --release --locked -p yonk \
    && install -m 0755 target/release/yonk /usr/local/bin/yonk

FROM ${BASE_IMAGE} AS base
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git tini \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 yonk \
    && useradd --system --uid 10001 --gid yonk --home-dir /home/yonk --create-home yonk \
    && git config --system --add safe.directory '*' \
    && mkdir -p /work && chown yonk:yonk /work
COPY --chmod=0755 packaging/runner/yonk-runner /usr/local/bin/yonk-runner
ENV YONK_REPO=/work \
    YONK_RUNNER_INTERVAL=0
WORKDIR /work
VOLUME ["/work"]
USER yonk:yonk
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/yonk-runner"]

FROM base AS prebuilt
ARG YONK_BINARY=packaging/runner/dist/yonk
COPY --chmod=0755 ${YONK_BINARY} /usr/local/bin/yonk

# For release.yml (multi-platform): the release's Linux binaries, one per
# platform at packaging/runner/dist/linux-<arch>/yonk (amd64, arm64). buildx
# sets TARGETARCH for each platform it builds.
FROM base AS release
ARG TARGETARCH
COPY --chmod=0755 packaging/runner/dist/linux-${TARGETARCH}/yonk /usr/local/bin/yonk
COPY packaging/runner/dist/linux-${TARGETARCH}/LICENSE packaging/runner/dist/linux-${TARGETARCH}/THIRD_PARTY_LICENSES.txt /usr/share/doc/yonk/

FROM base AS runtime
COPY --from=builder /usr/local/bin/yonk /usr/local/bin/yonk
