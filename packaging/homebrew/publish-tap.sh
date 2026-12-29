#!/bin/sh
# Render the Homebrew formula for a release and commit and push it to a
# checkout of the tap repo (kaiserarg/homebrew-yonk).
#
#   HOMEBREW_TAP_TOKEN=... packaging/homebrew/publish-tap.sh <version> <SHA256SUMS> <tap-dir>
#
# <tap-dir> is a git clone of the tap (a fresh `git clone`, as the release
# workflow makes). The script writes <tap-dir>/Formula/yonk.rb, commits it as
# "yonk <version>" and pushes HEAD to the tap's branch. Nothing is committed
# or pushed when render-formula.sh refuses (missing or malformed checksum),
# and a formula that is already up to date is a no-op (exit 0, no commit).
#
# Environment:
#   HOMEBREW_TAP_TOKEN   required unless YONK_TAP_NO_PUSH=1. A token with
#                        contents:write on the tap repo. It is passed to git as
#                        an HTTP header through GIT_CONFIG_* variables, never in
#                        a URL or on the command line, and never printed.
#   YONK_TAP_REMOTE      push URL (default https://github.com/kaiserarg/homebrew-yonk.git)
#   YONK_TAP_BRANCH      branch to push to (default main)
#   YONK_TAP_NO_PUSH=1   commit only; do not push and do not need a token
#   YONK_TAP_AUTHOR      commit author (default "yonk release <noreply@github.com>")

set -eu

err() {
    printf 'publish-tap: error: %s\n' "$1" >&2
    exit 1
}
say() {
    printf 'publish-tap: %s\n' "$1" >&2
}

[ $# -eq 3 ] || err "usage: $0 <version> <SHA256SUMS> <tap-dir>"
version=${1#v}
sums=$2
tap=$3
here=$(cd "$(dirname "$0")" && pwd)

remote=${YONK_TAP_REMOTE:-https://github.com/kaiserarg/homebrew-yonk.git}
branch=${YONK_TAP_BRANCH:-main}
author=${YONK_TAP_AUTHOR:-yonk release <noreply@github.com>}
no_push=${YONK_TAP_NO_PUSH:-}

case "$branch" in
    '' | -* | *[!0-9A-Za-z._/-]*) err "invalid branch: '$branch'" ;;
esac
if [ "$no_push" != 1 ] && [ -z "${HOMEBREW_TAP_TOKEN:-}" ]; then
    err "HOMEBREW_TAP_TOKEN is not set (set YONK_TAP_NO_PUSH=1 to commit without pushing)"
fi
[ -d "$tap" ] || err "not a directory: $tap"
git -C "$tap" rev-parse --is-inside-work-tree >/dev/null 2>&1 || err "not a git checkout: $tap"

# Render first, into a temporary file: a refused render leaves the tap alone.
tmp=$(mktemp 2>/dev/null || mktemp -t yonk-formula)
# shellcheck disable=SC2064 # expand $tmp now, on purpose
trap "rm -f '$tmp'" EXIT INT TERM
sh "$here/render-formula.sh" "$version" "$sums" >"$tmp" || err "render-formula.sh refused; the tap is unchanged"
[ -s "$tmp" ] || err "rendered formula is empty; the tap is unchanged"

mkdir -p "$tap/Formula"
cp "$tmp" "$tap/Formula/yonk.rb"
git -C "$tap" add Formula/yonk.rb

if git -C "$tap" diff --cached --quiet -- Formula/yonk.rb; then
    say "Formula/yonk.rb is already at $version; nothing to commit"
    committed=0
else
    name=${author% <*}
    email=${author##*<}
    email=${email%>}
    git -C "$tap" -c user.name="$name" -c user.email="$email" \
        commit --quiet -m "yonk $version" -- Formula/yonk.rb
    say "committed Formula/yonk.rb for yonk $version"
    committed=1
fi

if [ "$no_push" = 1 ]; then
    say "YONK_TAP_NO_PUSH=1; not pushing"
    exit 0
fi
[ "$committed" = 1 ] || say "pushing anyway, in case an earlier run committed but did not push"

# Basic auth header for GitHub's git-over-HTTPS. Passed through the
# environment (git >= 2.31) so the token is not in argv or in the remote URL.
auth=$(printf 'x-access-token:%s' "$HOMEBREW_TAP_TOKEN" | base64 | tr -d '\n')
GIT_CONFIG_COUNT=2
GIT_CONFIG_KEY_0=http.extraheader
GIT_CONFIG_VALUE_0="AUTHORIZATION: basic $auth"
GIT_CONFIG_KEY_1=credential.helper
GIT_CONFIG_VALUE_1=
GIT_TERMINAL_PROMPT=0
export GIT_CONFIG_COUNT GIT_CONFIG_KEY_0 GIT_CONFIG_VALUE_0 GIT_CONFIG_KEY_1 GIT_CONFIG_VALUE_1 GIT_TERMINAL_PROMPT

git -C "$tap" push --quiet "$remote" "HEAD:refs/heads/$branch" || err "push to the tap failed"
say "pushed to the tap ($branch)"
