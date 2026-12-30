# syntax=docker/dockerfile:1
#
# ghcr.io/kaiserarg/yonk: the `yonk` binary from a GitHub Release, plus git.
#
#   docker run --rm -v "$PWD:/repo" ghcr.io/kaiserarg/yonk merge ...
#
# The image does not compile Yonk. It downloads the release asset named in
# the contract in packaging/README.md (yonk-<target>.tar.gz, binary at the
# archive root), checks it against the release's SHA256SUMS and refuses to
# build on a mismatch or a missing entry. The release binaries link glibc
# (built on ubuntu-22.04), so the base is debian slim rather than alpine/musl.
#
# Build arguments:
#   YONK_VERSION       release to package: `latest` (default), `0.1.0` or `v0.1.0`
#   YONK_DOWNLOAD_URL  base URL of the assets, overriding GitHub Releases.
#                      `file:///ctx` reads them from the build context, which
#                      is how the PR job of .github/workflows/docker.yml tests
#                      a freshly built binary without a release.
#
# Release build (the context only needs to exist; it is not read):
#   docker buildx build --platform linux/amd64,linux/arm64 \
#     --build-arg YONK_VERSION=0.1.0 -f packaging/docker/Dockerfile packaging/docker

ARG BASE_IMAGE=debian:bookworm-slim

# Runs on the build machine's own platform (no emulation) and fetches the
# asset for the target platform.
FROM --platform=$BUILDPLATFORM ${BASE_IMAGE} AS fetch
ARG TARGETARCH
ARG YONK_VERSION=latest
ARG YONK_DOWNLOAD_URL=
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /fetch
RUN --mount=type=bind,target=/ctx \
    set -eu; \
    case "$TARGETARCH" in \
      amd64) target=x86_64-unknown-linux-gnu ;; \
      arm64) target=aarch64-unknown-linux-gnu ;; \
      *) echo "yonk image: unsupported TARGETARCH '$TARGETARCH'" >&2; exit 1 ;; \
    esac; \
    asset="yonk-${target}.tar.gz"; \
    if [ -n "$YONK_DOWNLOAD_URL" ]; then \
      base="${YONK_DOWNLOAD_URL%/}"; \
    elif [ "$YONK_VERSION" = latest ]; then \
      base="https://github.com/kaiserarg/yonk/releases/latest/download"; \
    else \
      base="https://github.com/kaiserarg/yonk/releases/download/v${YONK_VERSION#v}"; \
    fi; \
    echo "yonk image: $base/$asset"; \
    curl -fsSL --retry 3 -o "$asset" "$base/$asset"; \
    curl -fsSL --retry 3 -o SHA256SUMS "$base/SHA256SUMS"; \
    grep "  ${asset}\$" SHA256SUMS > asset.sha256 \
      || { echo "yonk image: no SHA256SUMS entry for $asset" >&2; exit 1; }; \
    sha256sum -c asset.sha256; \
    mkdir -p /out; \
    tar -xzf "$asset" -C /out yonk LICENSE THIRD_PARTY_LICENSES.txt; \
    chmod 0755 /out/yonk

FROM ${BASE_IMAGE}
# The mounted repository belongs to the host user, not to root in here;
# without safe.directory git refuses it as "dubious ownership".
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates git \
 && rm -rf /var/lib/apt/lists/* \
 && git config --system --add safe.directory '*'
COPY --from=fetch /out/yonk /usr/local/bin/yonk
COPY --from=fetch /out/LICENSE /out/THIRD_PARTY_LICENSES.txt /usr/share/doc/yonk/
LABEL org.opencontainers.image.source="https://github.com/kaiserarg/yonk" \
      org.opencontainers.image.description="Yonk: entity-level semantic merge for git" \
      org.opencontainers.image.licenses="Apache-2.0"
WORKDIR /repo
ENTRYPOINT ["yonk"]
CMD ["--help"]
