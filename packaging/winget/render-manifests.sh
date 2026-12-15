#!/bin/sh
# Fill the winget manifest templates from a release's SHA256SUMS.
#
#   packaging/winget/render-manifests.sh <version> <SHA256SUMS> <outdir> [template-dir]
#
# Writes kaiserarg.yonk.yaml, kaiserarg.yonk.installer.yaml and
# kaiserarg.yonk.locale.en-US.yaml into <outdir> (for winget-pkgs:
# manifests/k/kaiserarg/yonk/<version>/). <version> may carry a leading "v".
# Fails (exit 1, writing nothing) when the Windows zip is missing from
# SHA256SUMS or its checksum is malformed.

set -eu

err() {
    printf 'render-manifests: error: %s\n' "$1" >&2
    exit 1
}

[ $# -ge 3 ] || err "usage: $0 <version> <SHA256SUMS> <outdir> [template-dir]"
version=${1#v}
sums=$2
outdir=$3
tdir=${4:-$(dirname "$0")}

case "$version" in
    '' | *[!0-9A-Za-z.+-]*) err "invalid version: '$1'" ;;
esac
[ -f "$sums" ] || err "not found: $sums"

asset=yonk-x86_64-pc-windows-msvc.zip
sha=$(awk -v f="$asset" '$2 == f || $2 == "*" f { print $1; exit }' "$sums")
[ -n "$sha" ] || err "no checksum for $asset in $sums"
case "$sha" in
    *[!0-9a-f]*) err "malformed checksum for $asset: $sha" ;;
esac
[ ${#sha} -eq 64 ] || err "malformed checksum for $asset: $sha"
# winget-pkgs writes installer hashes in upper case.
sha=$(printf '%s' "$sha" | tr 'a-f' 'A-F')

files="kaiserarg.yonk.yaml kaiserarg.yonk.installer.yaml kaiserarg.yonk.locale.en-US.yaml"

# Render everything in memory first, so a failure writes nothing.
for f in $files; do
    [ -f "$tdir/$f" ] || err "not found: $tdir/$f"
    out=$(sed \
        -e '/^# Template:/d' \
        -e "s/@VERSION@/$version/g" \
        -e "s/@SHA256_X86_64_PC_WINDOWS_MSVC@/$sha/g" \
        "$tdir/$f")
    case "$out" in
        *@[A-Z0-9_]*@*) err "unfilled placeholder left in $f" ;;
    esac
done

mkdir -p "$outdir"
for f in $files; do
    sed \
        -e '/^# Template:/d' \
        -e "s/@VERSION@/$version/g" \
        -e "s/@SHA256_X86_64_PC_WINDOWS_MSVC@/$sha/g" \
        "$tdir/$f" > "$outdir/$f"
done
