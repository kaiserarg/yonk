#!/usr/bin/env bash
# Helper for the `setup-yonk` composite action (setup-action/action.yml).
#
#   setup-yonk.sh resolve   pick the release asset, version and install dir
#   setup-yonk.sh install   download + verify + extract (unless already there),
#                           add to PATH and print `yonk --version`
#
# Inputs come from the environment (never interpolated into shell code):
#   INPUT_VERSION       latest | 0.1.0 | v0.1.0
#   INPUT_DOWNLOAD_URL  base URL or local directory holding the release assets
#                       (overrides INPUT_VERSION, disables the cache)
#   INPUT_CACHE         true | false
#   RUNNER_OS, RUNNER_ARCH, RUNNER_TOOL_CACHE, RUNNER_TEMP,
#   GITHUB_OUTPUT, GITHUB_PATH   (set by the Actions runner)
#   YONK_RELEASES_URL   GitHub releases URL (default kaiserarg/yonk; tests)
#
# `install` reads the values `resolve` wrote: YONK_ASSET, YONK_BASE, YONK_DIR.
#
# Release asset contract (packaging/README.md): yonk-<target>.tar.gz (unix)
# or yonk-<target>.zip (Windows), binary at the archive root, plus SHA256SUMS
# in `sha256sum` format covering every archive.

set -euo pipefail

RELEASES=${YONK_RELEASES_URL:-https://github.com/kaiserarg/yonk/releases}

err() {
    echo "::error title=setup-yonk::$1" >&2
    exit 1
}

out() {
    if [ -n "${GITHUB_OUTPUT:-}" ]; then
        printf '%s=%s\n' "$1" "$2" >> "$GITHUB_OUTPUT"
    fi
    printf 'setup-yonk: %s=%s\n' "$1" "$2"
}

# Native path for the runner (Windows form under Git Bash), and back.
native() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s\n' "$1"; fi; }
posix() { if command -v cygpath >/dev/null 2>&1; then cygpath -u "$1"; else printf '%s\n' "$1"; fi; }

target_triple() {
    local os=${RUNNER_OS:-} arch=${RUNNER_ARCH:-}
    case "$arch" in
        X64) arch=x86_64 ;;
        ARM64) arch=aarch64 ;;
        *) err "unsupported runner architecture '${arch}' (Yonk ships X64 and ARM64 builds)" ;;
    esac
    case "$os" in
        Linux) echo "${arch}-unknown-linux-gnu" ;;
        macOS) echo "${arch}-apple-darwin" ;;
        Windows) echo "${arch}-pc-windows-msvc" ;;
        *) err "unsupported runner OS '${os}'" ;;
    esac
}

# The tag `releases/latest` redirects to, read from the redirect alone (no API call).
# It skips pre-releases, so there may be none.
latest_tag() {
    local url hint="set the \`version\` input to a release listed at $RELEASES"
    url=$(curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o /dev/null -w '%{url_effective}' "$RELEASES/latest") \
        || err "found no stable release: could not read $RELEASES/latest; $hint"
    case "$url" in
        */releases/tag/*) echo "${url##*/releases/tag/}" ;;
        *) err "found no stable Yonk release at $RELEASES/latest; $hint" ;;
    esac
}

resolve() {
    local target ext asset version base dir cache url
    target=$(target_triple)
    case "$target" in *windows*) ext=zip ;; *) ext=tar.gz ;; esac
    asset="yonk-${target}.${ext}"
    url=${INPUT_DOWNLOAD_URL:-}
    version=${INPUT_VERSION:-latest}
    [ -n "$version" ] || version=latest
    cache=${INPUT_CACHE:-true}
    case "$cache" in true | false) ;; *) err "input 'cache' must be true or false, got '$cache'" ;; esac

    if [ -n "$url" ]; then
        base=${url%/}
        case "$base" in *://*) ;; *) base=$(posix "$base") ;; esac
        version=custom
        cache=false
        # Fresh dir per run: a download-url build is never reused.
        dir="$(posix "${RUNNER_TEMP:-${TMPDIR:-/tmp}}")/setup-yonk/custom-${target}"
    else
        if [ "$version" = latest ]; then
            version=$(latest_tag) || exit 1
        fi
        [[ "$version" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]+)?$ ]] \
            || err "input 'version' must be 'latest' or a version like 0.1.0 or v0.1.0, got '$version'"
        version="v${version#v}"
        base="$RELEASES/download/$version"
        local root=${RUNNER_TOOL_CACHE:-${RUNNER_TEMP:-${TMPDIR:-/tmp}}}
        dir="$(posix "$root")/yonk/${version#v}/${target}"
    fi

    out target "$target"
    out asset "$asset"
    out version "$version"
    out base "$base"
    out dir "$(native "$dir")"
    out cache "$cache"
    out cache-key "setup-yonk-${version}-${target}"
}

fetch() {
    case "$1" in
        *://*)
            curl --proto '=https,file' --tlsv1.2 -fsSL --retry 3 "$1" -o "$2" || err "download failed: $1" ;;
        *)
            [ -f "$1" ] || err "not found: $1"
            cp "$1" "$2" ;;
    esac
}

# The checksum SHA256SUMS ($2) lists for asset $1, or nothing.
sum_for() {
    awk -v f="$1" '$2 == f || $2 == "*" f { print $1; exit }' "$2" | tr -d '\r'
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        err "need sha256sum or shasum to verify the download"
    fi
}

extract() {
    case "$1" in
        *.zip)
            if command -v unzip >/dev/null 2>&1; then
                unzip -q -o "$1" -d "$2"
            elif command -v 7z >/dev/null 2>&1; then
                7z x -y "-o$2" "$1" >/dev/null
            else
                pwsh -NoProfile -Command "Expand-Archive -Force -LiteralPath '$(native "$1")' -DestinationPath '$(native "$2")'"
            fi ;;
        *) tar -xzf "$1" -C "$2" ;;
    esac
}

install() {
    local asset=${YONK_ASSET:?} base=${YONK_BASE:?} dir bin exe tmp expected actual found
    dir=$(posix "${YONK_DIR:?}")
    case "$asset" in *.zip) exe=yonk.exe ;; *) exe=yonk ;; esac
    bin="$dir/$exe"

    if [ "${YONK_VERSION_RESOLVED:-}" = custom ]; then
        rm -rf "$dir"
    fi
    if [ -x "$bin" ]; then
        echo "setup-yonk: using cached $bin"
    else
        tmp=$(mktemp -d)
        # shellcheck disable=SC2064 # expand $tmp now, on purpose
        trap "rm -rf '$tmp'" EXIT
        fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS"
        expected=$(sum_for "$asset" "$tmp/SHA256SUMS")
        # Releases before the Windows ARM64 build ship only the x64 zip, which
        # Windows on ARM runs under emulation.
        if [ -z "$expected" ] && [ "$asset" = yonk-aarch64-pc-windows-msvc.zip ]; then
            asset=yonk-x86_64-pc-windows-msvc.zip
            expected=$(sum_for "$asset" "$tmp/SHA256SUMS")
            [ -z "$expected" ] \
                || echo "::warning title=setup-yonk::this release has no Windows ARM64 build; installing the x64 one (runs under emulation)" >&2
        fi
        [ -n "$expected" ] || err "no checksum for $asset in SHA256SUMS"
        echo "setup-yonk: downloading $asset from $base"
        fetch "$base/$asset" "$tmp/$asset"
        actual=$(sha256_of "$tmp/$asset")
        [ "$expected" = "$actual" ] || err "checksum mismatch for $asset (expected $expected, got $actual)"
        echo "setup-yonk: checksum verified ($actual)"

        mkdir -p "$tmp/x"
        extract "$tmp/$asset" "$tmp/x" || err "could not extract $asset"
        found="$tmp/x/$exe"
        [ -f "$found" ] || found=$(find "$tmp/x" -type f -name "$exe" | head -n 1)
        [ -n "$found" ] && [ -f "$found" ] || err "no '$exe' inside $asset"
        mkdir -p "$dir"
        cp "$found" "$dir/.$exe.tmp.$$"
        chmod 755 "$dir/.$exe.tmp.$$"
        mv -f "$dir/.$exe.tmp.$$" "$bin"
    fi

    local line
    line=$("$bin" --version) || err "$bin --version failed"
    echo "setup-yonk: $line"
    if [ -n "${GITHUB_PATH:-}" ]; then
        native "$dir" >> "$GITHUB_PATH"
    fi
    out path "$(native "$bin")"
    out yonk-version "${line##* }"
}

case "${1:-}" in
    resolve) resolve ;;
    install) install ;;
    *) err "usage: setup-yonk.sh resolve|install" ;;
esac
