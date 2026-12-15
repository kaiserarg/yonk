#!/bin/sh
# Point the draft homebrew-core formula (packaging/homebrew-core/yonk.rb) at a
# release: rewrites the url's tag and the sha256 of the source tarball.
#
#   packaging/homebrew-core/update.sh [<version>] [<source tarball>]
#
# <version> defaults to [workspace.package] version in Cargo.toml and may carry
# a leading "v". The tarball is GitHub's archive of tag v<version>; when not
# given it is downloaded (curl, else wget). Fails (exit 1) without touching the
# formula when the version is invalid or the download fails.

set -eu

err() {
    printf 'homebrew-core/update: error: %s\n' "$1" >&2
    exit 1
}

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
formula="$here/yonk.rb"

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

url="https://github.com/kaiserarg/yonk/archive/refs/tags/v$version.tar.gz"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

tarball=${2:-}
if [ -z "$tarball" ]; then
    tarball="$tmp/yonk-$version.tar.gz"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -o "$tarball" "$url" || err "download failed: $url"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$tarball" "$url" || err "download failed: $url"
    else
        err "need curl or wget to download $url"
    fi
fi
[ -f "$tarball" ] || err "not found: $tarball"

if command -v sha256sum >/dev/null 2>&1; then
    sha=$(sha256sum "$tarball" | awk '{ print $1 }')
else
    sha=$(shasum -a 256 "$tarball" | awk '{ print $1 }')
fi
case "$sha" in
    *[!0-9a-f]* | '') err "could not checksum $tarball" ;;
esac
[ ${#sha} -eq 64 ] || err "could not checksum $tarball"

sed \
    -e "s|^  url \"https://github.com/kaiserarg/yonk/archive/refs/tags/v[^\"]*\.tar\.gz\"\$|  url \"$url\"|" \
    -e "s|^  sha256 \"[0-9a-f]*\"\$|  sha256 \"$sha\"|" \
    "$formula" > "$tmp/yonk.rb"
grep -qF "  url \"$url\"" "$tmp/yonk.rb" || err "no url line to rewrite in $formula"
grep -qF "  sha256 \"$sha\"" "$tmp/yonk.rb" || err "no sha256 line to rewrite in $formula"
cat "$tmp/yonk.rb" > "$formula"
printf 'homebrew-core/update: yonk.rb at v%s (sha256 %s)\n' "$version" "$sha"
