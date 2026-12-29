#!/bin/sh
# Render the Homebrew formula and run `brew audit --strict` on it from a
# throwaway local tap, the way a tap release would see it.
#
#   packaging/homebrew/audit-formula.sh [<version> [<SHA256SUMS>]]
#
# Without SHA256SUMS a placeholder one (valid-looking checksums) is generated,
# so the template's structure and style can be audited before any release
# exists. With a real release's SHA256SUMS, set:
#
#   YONK_AUDIT_ONLINE=1    also run `brew audit --online` (fetches the URLs)
#   YONK_AUDIT_INSTALL=1   also `brew install` the formula and run `brew test`
#   YONK_FORMULA_TEMPLATE  template to render (default: yonk.rb.in next to this)
#
# Needs `brew` on PATH (or BREW=/path/to/brew). The temporary tap is removed on
# exit. Exits non-zero when the formula cannot be rendered or audit fails.

set -eu

err() {
    printf 'audit-formula: error: %s\n' "$1" >&2
    exit 1
}

here=$(cd "$(dirname "$0")" && pwd)
version=${1:-0.0.0}
sums=${2:-}
template=${YONK_FORMULA_TEMPLATE:-$here/yonk.rb.in}
brew=${BREW:-brew}
tap=yonk-audit/local

command -v "$brew" >/dev/null 2>&1 || err "brew not found (set BREW or install Homebrew)"

work=$(mktemp -d 2>/dev/null || mktemp -d -t yonk-brew-audit)
cleanup() {
    "$brew" untap --force "$tap" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT INT TERM

if [ -z "$sums" ]; then
    sums="$work/SHA256SUMS"
    i=0
    for t in aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu; do
        i=$((i + 1))
        printf '%064d  yonk-%s.tar.gz\n' "$i" "$t" >>"$sums"
    done
fi

sh "$here/render-formula.sh" "$version" "$sums" "$template" >"$work/yonk.rb" ||
    err "could not render the formula"

# A clean slate: a tap left behind by an interrupted run would make tap-new fail.
"$brew" untap --force "$tap" >/dev/null 2>&1 || true
"$brew" tap-new --no-git "$tap" >/dev/null ||
    err "brew tap-new $tap failed"
# Homebrew refuses to load formulae from a tap it has not been told to trust
# ("Refusing to load formula ... from untrusted tap"). Older brew has no
# `trust` command; there the call fails harmlessly and the audit runs as before.
"$brew" trust "$tap" >/dev/null 2>&1 || true
tapdir=$("$brew" --repository "$tap")
cp "$work/yonk.rb" "$tapdir/Formula/yonk.rb"

set -- --strict
[ "${YONK_AUDIT_ONLINE:-0}" = 1 ] && set -- "$@" --online
printf '== brew audit %s --formula %s/yonk\n' "$*" "$tap"
"$brew" audit "$@" --formula "$tap/yonk" || err "brew audit failed"

if [ "${YONK_AUDIT_INSTALL:-0}" = 1 ]; then
    printf '== brew install + test %s/yonk\n' "$tap"
    "$brew" install --formula "$tap/yonk" || err "brew install failed"
    "$brew" test "$tap/yonk" || err "brew test failed"
    "$brew" uninstall --formula "$tap/yonk" >/dev/null 2>&1 || true
fi

printf 'audit-formula: OK (%s)\n' "$version"
