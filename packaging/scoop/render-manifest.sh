#!/bin/sh
# Fill the Scoop manifest template from a release's SHA256SUMS.
#
#   packaging/scoop/render-manifest.sh <version> <SHA256SUMS> [template] > yonk.json
#
# <version> may carry a leading "v". Fails (exit 1, nothing on stdout) when a
# Windows zip (x64 or ARM64) is missing from SHA256SUMS or its checksum is
# malformed, so a half-filled manifest is never published.

set -eu

err() {
    printf 'render-manifest: error: %s\n' "$1" >&2
    exit 1
}

[ $# -ge 2 ] || err "usage: $0 <version> <SHA256SUMS> [template]"
version=${1#v}
sums=$2
template=${3:-$(dirname "$0")/yonk.json}

case "$version" in
    '' | *[!0-9A-Za-z.+-]*) err "invalid version: '$1'" ;;
esac
[ -f "$sums" ] || err "not found: $sums"
[ -f "$template" ] || err "not found: $template"

sha_for() {
    asset=yonk-$1.zip
    sha=$(awk -v f="$asset" '$2 == f || $2 == "*" f { print $1; exit }' "$sums")
    [ -n "$sha" ] || err "no checksum for $asset in $sums"
    case "$sha" in
        *[!0-9a-f]*) err "malformed checksum for $asset: $sha" ;;
    esac
    [ ${#sha} -eq 64 ] || err "malformed checksum for $asset: $sha"
    printf '%s\n' "$sha"
}

x64=$(sha_for x86_64-pc-windows-msvc)
arm64=$(sha_for aarch64-pc-windows-msvc)

out=$(sed \
    -e "s/@VERSION@/$version/g" \
    -e "s/@SHA256_X86_64_PC_WINDOWS_MSVC@/$x64/g" \
    -e "s/@SHA256_AARCH64_PC_WINDOWS_MSVC@/$arm64/g" \
    "$template")

case "$out" in
    *@[A-Z0-9_]*@*) err "unfilled placeholder left in manifest" ;;
esac
printf '%s\n' "$out"
