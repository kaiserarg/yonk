#!/bin/sh
# Fill the Homebrew formula template from a release's SHA256SUMS.
#
#   packaging/homebrew/render-formula.sh <version> <SHA256SUMS> [template] > yonk.rb
#
# <version> may carry a leading "v". Fails (exit 1, nothing on stdout) when a
# platform archive is missing from SHA256SUMS or a checksum is malformed, so a
# half-filled formula is never published.

set -eu

err() {
    printf 'render-formula: error: %s\n' "$1" >&2
    exit 1
}

[ $# -ge 2 ] || err "usage: $0 <version> <SHA256SUMS> [template]"
version=${1#v}
sums=$2
template=${3:-$(dirname "$0")/yonk.rb.in}

case "$version" in
    '' | *[!0-9A-Za-z.+-]*) err "invalid version: '$1'" ;;
esac
[ -f "$sums" ] || err "not found: $sums"
[ -f "$template" ] || err "not found: $template"

sha_for() {
    sha=$(awk -v f="yonk-$1.tar.gz" '$2 == f || $2 == "*" f { print $1; exit }' "$sums")
    [ -n "$sha" ] || err "no checksum for yonk-$1.tar.gz in $sums"
    case "$sha" in
        *[!0-9a-f]*) err "malformed checksum for yonk-$1.tar.gz: $sha" ;;
    esac
    [ ${#sha} -eq 64 ] || err "malformed checksum for yonk-$1.tar.gz: $sha"
    printf '%s\n' "$sha"
}

a_mac=$(sha_for aarch64-apple-darwin)
x_mac=$(sha_for x86_64-apple-darwin)
a_lin=$(sha_for aarch64-unknown-linux-gnu)
x_lin=$(sha_for x86_64-unknown-linux-gnu)

out=$(sed \
    -e "s/@VERSION@/$version/g" \
    -e "s/@SHA256_AARCH64_APPLE_DARWIN@/$a_mac/g" \
    -e "s/@SHA256_X86_64_APPLE_DARWIN@/$x_mac/g" \
    -e "s/@SHA256_AARCH64_UNKNOWN_LINUX_GNU@/$a_lin/g" \
    -e "s/@SHA256_X86_64_UNKNOWN_LINUX_GNU@/$x_lin/g" \
    "$template")

case "$out" in
    *@[A-Z0-9_]*@*) err "unfilled placeholder left in formula" ;;
esac
printf '%s\n' "$out"
