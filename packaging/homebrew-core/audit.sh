#!/bin/sh
# Run `brew audit --new --strict` on the draft homebrew-core formula
# (packaging/homebrew-core/yonk.rb) from a throwaway local tap.
#
#   packaging/homebrew-core/audit.sh
#
# `--new` implies `--strict` and `--online` in current Homebrew, so the audit
# fetches the homepage and checks the `head` Git URL. The repository-notability
# bar (stars, forks, age; see README.md) only applies to formulae in
# homebrew/core itself, not to this throwaway tap, so a pre-release repo passes.
# While `sha256` is still the all-zeros placeholder that update.sh replaces at
# the first release, the source tarball (tag v<version>) does not exist yet and
# its URL would 404, so the script then skips the `urls` audit
# (`--except=urls`) and says so: a passing audit then says nothing about the
# tarball or its checksum. With a real sha256 the full audit runs.
#
# Needs `brew` on PATH (or BREW=/path/to/brew). The temporary tap is removed on
# exit. Exits non-zero when the audit fails.

set -eu

err() {
    printf 'homebrew-core/audit: error: %s\n' "$1" >&2
    exit 1
}

here=$(cd "$(dirname "$0")" && pwd)
formula="$here/yonk.rb"
brew=${BREW:-brew}
tap=yonk-audit/hbcore

[ -f "$formula" ] || err "not found: $formula"
command -v "$brew" >/dev/null 2>&1 || err "brew not found (set BREW or install Homebrew)"

set -- --new --strict
if grep -q '^  sha256 "0\{64\}"$' "$formula"; then
    printf 'homebrew-core/audit: note: sha256 is the all-zeros placeholder (no release yet);\n'
    printf 'homebrew-core/audit: note: skipping the source URL audit, the tarball and its checksum are not checked.\n'
    set -- "$@" --except=urls
fi

cleanup() {
    "$brew" untap --force "$tap" >/dev/null 2>&1 || true
}
trap cleanup EXIT INT TERM

# A clean slate: a tap left behind by an interrupted run would make tap-new fail.
"$brew" untap --force "$tap" >/dev/null 2>&1 || true
"$brew" tap-new --no-git "$tap" >/dev/null || err "brew tap-new $tap failed"
# Homebrew refuses to load formulae from a tap it has not been told to trust
# ("Refusing to load formula ... from untrusted tap"). Older brew has no
# `trust` command; there the call fails harmlessly and the audit runs as before.
"$brew" trust "$tap" >/dev/null 2>&1 || true
tapdir=$("$brew" --repository "$tap")
[ -d "$tapdir" ] || err "brew --repository $tap gave no directory: '$tapdir'"
mkdir -p "$tapdir/Formula"
cp "$formula" "$tapdir/Formula/yonk.rb"

printf '== brew audit %s --formula %s/yonk\n' "$*" "$tap"
"$brew" audit "$@" --formula "$tap/yonk" || err "brew audit failed"
printf 'homebrew-core/audit: OK\n'
