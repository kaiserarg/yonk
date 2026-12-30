#!/bin/sh
# Install the `yonk` binary from a GitHub Release.
#
#   curl -fsSL https://raw.githubusercontent.com/kaiserarg/yonk/main/install.sh | sh
#
# Environment variables (all optional):
#   YONK_VERSION       version to install, e.g. 0.1.0 or v0.1.0 (default: latest,
#                      the newest stable release; betas must be named)
#   YONK_INSTALL_DIR   where to put the binary (default: $HOME/.local/bin)
#   YONK_DOWNLOAD_URL  base URL or local directory holding the release assets;
#                      overrides YONK_VERSION (used by tests and mirrors)
#   YONK_TARGET        Rust target triple to install, overriding detection
#
# Release asset contract (see packaging/README.md): each release carries
# `yonk-<target>.tar.gz` (the `yonk` binary at the archive root) and a
# `SHA256SUMS` file in `sha256sum` format covering every archive.

set -eu

REPO="kaiserarg/yonk"

say() {
    printf 'yonk-install: %s\n' "$1"
}

err() {
    printf 'yonk-install: error: %s\n' "$1" >&2
    exit 1
}

need() {
    command -v "$1" >/dev/null 2>&1 || err "need '$1' (command not found)"
}

detect_target() {
    os=$(uname -s)
    arch=$(uname -m)
    case "$arch" in
        x86_64 | amd64) arch=x86_64 ;;
        arm64 | aarch64) arch=aarch64 ;;
        *) err "unsupported CPU architecture: $arch" ;;
    esac
    case "$os" in
        Linux) printf '%s-unknown-linux-gnu\n' "$arch" ;;
        Darwin) printf '%s-apple-darwin\n' "$arch" ;;
        MINGW* | MSYS* | CYGWIN* | Windows_NT)
            err "Windows is not supported by this script; use 'npm i -g yonk-cli' or download the release zip" ;;
        *) err "unsupported operating system: $os" ;;
    esac
}

# fetch <source> <dest>: copy from a local directory or download over HTTPS.
fetch() {
    failed="download failed: $1${no_stable:-}"
    case "$1" in
        *://*)
            if command -v curl >/dev/null 2>&1; then
                curl --proto '=https,file' --tlsv1.2 -fsSL "$1" -o "$2" || err "$failed"
            elif command -v wget >/dev/null 2>&1; then
                wget -q -O "$2" "$1" || err "$failed"
            else
                err "need 'curl' or 'wget' to download"
            fi
            ;;
        *)
            [ -f "$1" ] || err "not found: $1"
            cp "$1" "$2"
            ;;
    esac
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        err "need 'sha256sum' or 'shasum' to verify the download"
    fi
}

main() {
    need uname
    need tar
    need mktemp

    target=${YONK_TARGET:-$(detect_target)}
    asset="yonk-$target.tar.gz"
    no_stable=""

    if [ -n "${YONK_DOWNLOAD_URL:-}" ]; then
        base=${YONK_DOWNLOAD_URL%/}
    else
        version=${YONK_VERSION:-latest}
        case "$version" in
            latest)
                base="https://github.com/$REPO/releases/latest/download"
                # GitHub's "latest" skips betas, so there may be none yet.
                no_stable=" (found no stable release there: set YONK_VERSION, the \`version\` input of the GitHub Actions, to a release listed at https://github.com/$REPO/releases)"
                ;;
            v*) base="https://github.com/$REPO/releases/download/$version" ;;
            *) base="https://github.com/$REPO/releases/download/v$version" ;;
        esac
    fi

    install_dir=${YONK_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}

    tmp=$(mktemp -d 2>/dev/null || mktemp -d -t yonk-install)
    # shellcheck disable=SC2064 # expand $tmp now, on purpose
    trap "rm -rf '$tmp'" EXIT INT TERM

    say "downloading $asset from $base"
    fetch "$base/$asset" "$tmp/$asset"
    fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS"

    expected=$(awk -v f="$asset" '$2 == f || $2 == "*" f { print $1; exit }' "$tmp/SHA256SUMS")
    [ -n "$expected" ] || err "no checksum for $asset in SHA256SUMS"
    actual=$(sha256_of "$tmp/$asset")
    if [ "$expected" != "$actual" ]; then
        err "checksum mismatch for $asset (expected $expected, got $actual)"
    fi
    say "checksum verified"

    mkdir "$tmp/x"
    tar -xzf "$tmp/$asset" -C "$tmp/x" || err "could not extract $asset"
    if [ -f "$tmp/x/yonk" ]; then
        bin="$tmp/x/yonk"
    else
        bin=$(find "$tmp/x" -type f -name yonk | head -n 1)
    fi
    [ -n "$bin" ] && [ -f "$bin" ] || err "no 'yonk' binary inside $asset"

    mkdir -p "$install_dir" || err "cannot create $install_dir"
    # Copy then rename so a running yonk is never left half-written.
    cp "$bin" "$install_dir/.yonk.tmp.$$" || err "cannot write to $install_dir"
    chmod 755 "$install_dir/.yonk.tmp.$$"
    mv -f "$install_dir/.yonk.tmp.$$" "$install_dir/yonk"
    say "installed $install_dir/yonk"

    case ":${PATH:-}:" in
        *":$install_dir:"*) ;;
        *) say "note: $install_dir is not on your PATH; add it, e.g. export PATH=\"$install_dir:\$PATH\"" ;;
    esac
    say "next: run 'yonk setup' inside a git repository"
}

main "$@"
