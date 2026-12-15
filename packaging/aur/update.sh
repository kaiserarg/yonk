#!/bin/sh
# Bump the AUR packages (packaging/aur/yonk and packaging/aur/yonk-bin) to a
# release: rewrites pkgver, pkgrel and sha256sums in each PKGBUILD and .SRCINFO.
#
#   packaging/aur/update.sh [<version>] [<SHA256SUMS>] [<yonk-<version>.crate>]
#
# <version> defaults to [workspace.package] version in Cargo.toml and may carry
# a leading "v". <SHA256SUMS> is the GitHub Release's checksum file and the
# crate is the crates.io tarball; either one that is not given is downloaded
# (curl, else wget). pkgrel goes back to 1 when the version changes and is
# kept otherwise. Fails (exit 1) without touching any file when a checksum is
# missing or malformed, so a half-updated package is never published.

set -eu

err() {
    printf 'aur/update: error: %s\n' "$1" >&2
    exit 1
}

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)

if [ $# -ge 1 ] && [ -n "$1" ]; then
    version=${1#v}
else
    version=$(awk '
        /^\[/ { inpkg = ($0 == "[workspace.package]"); next }
        inpkg && $1 == "version" { gsub(/[" ]/, "", $3); print $3; exit }
    ' "$root/Cargo.toml")
fi
case "$version" in
    '' | *[!0-9A-Za-z.+-]*) err "invalid version: '$version'" ;;
esac

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

fetch() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -o "$2" "$1" || err "download failed: $1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1" || err "download failed: $1"
    else
        err "need curl or wget to download $1"
    fi
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{ print $1 }'
    else
        shasum -a 256 "$1" | awk '{ print $1 }'
    fi
}

check_sha() {
    case "$2" in
        *[!0-9a-f]* | '') err "malformed checksum for $1: '$2'" ;;
    esac
    [ ${#2} -eq 64 ] || err "malformed checksum for $1: '$2'"
}

sums=${2:-}
if [ -z "$sums" ]; then
    sums="$tmp/SHA256SUMS"
    fetch "https://github.com/kaiserarg/yonk/releases/download/v$version/SHA256SUMS" "$sums"
fi
[ -f "$sums" ] || err "not found: $sums"

crate=${3:-}
if [ -z "$crate" ]; then
    crate="$tmp/yonk-$version.crate"
    fetch "https://static.crates.io/crates/yonk/yonk-$version.crate" "$crate"
fi
[ -f "$crate" ] || err "not found: $crate"

sum_for() {
    sha=$(awk -v f="yonk-$1.tar.gz" '$2 == f || $2 == "*" f { print $1; exit }' "$sums")
    [ -n "$sha" ] || err "no checksum for yonk-$1.tar.gz in $sums"
    check_sha "yonk-$1.tar.gz" "$sha"
    printf '%s\n' "$sha"
}

sha_x86=$(sum_for x86_64-unknown-linux-gnu)
sha_arm=$(sum_for aarch64-unknown-linux-gnu)
sha_src=$(sha256 "$crate")
check_sha "$crate" "$sha_src"

old=$(sed -n 's/^pkgver=//p' "$here/yonk/PKGBUILD")
[ -n "$old" ] || err "no pkgver in $here/yonk/PKGBUILD"
rel=$(sed -n 's/^pkgrel=//p' "$here/yonk/PKGBUILD")
[ "$old" = "$version" ] || rel=1
old_re=$(printf '%s' "$old" | sed 's/[.]/\\./g')

# rewrite <file> <sed script>: into $tmp first, so every file is checked
# before any is replaced.
rewrite() {
    out="$tmp/$(printf '%s' "$1" | tr '/' '_')"
    sed "$2" "$1" > "$out"
    printf '%s %s\n' "$out" "$1" >> "$tmp/moves"
}

for pkg in yonk yonk-bin; do
    rewrite "$here/$pkg/PKGBUILD" "
        s/^pkgver=.*/pkgver=$version/
        s/^pkgrel=.*/pkgrel=$rel/
        s/^sha256sums=.*/sha256sums=('$sha_src')/
        s/^sha256sums_x86_64=.*/sha256sums_x86_64=('$sha_x86')/
        s/^sha256sums_aarch64=.*/sha256sums_aarch64=('$sha_arm')/
    "
    rewrite "$here/$pkg/.SRCINFO" "
        s/^	pkgver = .*/	pkgver = $version/
        s/^	pkgrel = .*/	pkgrel = $rel/
        s/^	sha256sums = .*/	sha256sums = $sha_src/
        s/^	sha256sums_x86_64 = .*/	sha256sums_x86_64 = $sha_x86/
        s/^	sha256sums_aarch64 = .*/	sha256sums_aarch64 = $sha_arm/
        /^	source/s/-$old_re\\([.-]\\)/-$version\\1/g
        /^	source/s/\\/v$old_re\\//\\/v$version\\//g
        /^	provides = /s/=$old_re\$/=$version/
    "
done

while read -r from to; do
    mv "$from" "$to"
done < "$tmp/moves"
printf 'aur/update: yonk and yonk-bin at %s-%s\n' "$version" "$rel"
