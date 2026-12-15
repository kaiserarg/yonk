#!/bin/sh
# Tests for packaging/homebrew/publish-tap.sh against a local bare "tap" repo.
# No network: the push URL is a local path. Run from anywhere:
#
#   sh packaging/tests/test-publish-tap.sh
#
# Also run by `cargo test -p yonk` (crates/yonk/tests/packaging.rs).

set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
publish="$root/packaging/homebrew/publish-tap.sh"
work=$(mktemp -d 2>/dev/null || mktemp -d -t yonk-tap-test)
# shellcheck disable=SC2064 # expand $work now, on purpose
trap "rm -rf '$work'" EXIT INT TERM

fail() {
    printf 'FAIL: %s\n' "$1" >&2
    exit 1
}
ok() {
    printf 'ok - %s\n' "$1"
}

# Keep the user's git config out of the test.
HOME="$work/home"
GIT_CONFIG_NOSYSTEM=1
export HOME GIT_CONFIG_NOSYSTEM
unset GIT_CONFIG_GLOBAL 2>/dev/null || true
mkdir -p "$HOME"


# Fake SHA256SUMS for the four formula targets.
sums="$work/SHA256SUMS"
{
    printf '%s  yonk-x86_64-unknown-linux-gnu.tar.gz\n' "$(printf '%064d' 1)"
    printf '%s  yonk-aarch64-unknown-linux-gnu.tar.gz\n' "$(printf '%064d' 2)"
    printf '%s  yonk-x86_64-apple-darwin.tar.gz\n' "$(printf '%064d' 3)"
    printf '%s  yonk-aarch64-apple-darwin.tar.gz\n' "$(printf 'a%063d' 4)"
    printf '%s  yonk-x86_64-pc-windows-msvc.zip\n' "$(printf '%064d' 5)"
} >"$sums"

# A bare tap with one commit on main, and a fresh clone of it.
remote="$work/homebrew-yonk.git"
git init --quiet --bare --initial-branch=main "$remote"
seed="$work/seed"
git init --quiet --initial-branch=main "$seed"
printf '# homebrew-yonk\n' >"$seed/README.md"
git -C "$seed" add README.md
git -C "$seed" -c user.name=t -c user.email=t@t commit --quiet -m init
git -C "$seed" push --quiet "$remote" main
tap="$work/tap"
git clone --quiet "$remote" "$tap"

run() {
    YONK_TAP_REMOTE="$remote" HOMEBREW_TAP_TOKEN=test-token-not-real sh "$publish" "$@"
}
remote_head() { git --git-dir="$remote" rev-parse main; }
remote_count() { git --git-dir="$remote" rev-list --count main; }

# 1. Publishes: commit "yonk 1.2.3" with the rendered formula, pushed to main.
run v1.2.3 "$sums" "$tap" 2>"$work/err1" || { cat "$work/err1" >&2; fail "publish v1.2.3"; }
[ "$(remote_count)" = 2 ] || fail "expected one new commit on the tap"
[ "$(git --git-dir="$remote" log -1 --format=%s main)" = "yonk 1.2.3" ] || fail "commit message"
git --git-dir="$remote" show main:Formula/yonk.rb >"$work/pushed.rb"
sh "$root/packaging/homebrew/render-formula.sh" 1.2.3 "$sums" >"$work/expected.rb"
cmp -s "$work/pushed.rb" "$work/expected.rb" || fail "pushed formula differs from render-formula.sh output"
grep -q 'download/v1.2.3/yonk-aarch64-apple-darwin.tar.gz' "$work/pushed.rb" || fail "formula URL"
grep -q "$(printf 'a%063d' 4)" "$work/pushed.rb" || fail "formula checksum"
if grep -q test-token-not-real "$work/err1"; then fail "token printed"; fi
if git -C "$tap" config --get-regexp '.*' | grep -q test-token-not-real; then
    fail "token stored in the tap's git config"
fi
ok "renders, commits and pushes Formula/yonk.rb"

# 2. Same version again: no new commit, exit 0.
run 1.2.3 "$sums" "$tap" 2>/dev/null || fail "re-publish of the same version failed"
[ "$(remote_count)" = 2 ] || fail "re-publish made a commit"
ok "same version again is a no-op"

# 3. Missing checksum: refuses, tap and remote unchanged.
grep -v aarch64-apple-darwin "$sums" >"$work/partial"
before=$(remote_head)
if run 1.2.4 "$work/partial" "$tap" 2>/dev/null; then fail "published with a missing checksum"; fi
[ "$(remote_head)" = "$before" ] || fail "remote changed after a refused render"
git -C "$tap" diff --quiet HEAD || fail "tap working tree changed after a refused render"
[ "$(git -C "$tap" rev-parse HEAD)" = "$before" ] || fail "tap committed after a refused render"
ok "refuses a missing checksum and leaves the tap alone"

# 4. No token: refuses before touching anything.
before_local=$(git -C "$tap" rev-parse HEAD)
if YONK_TAP_REMOTE="$remote" HOMEBREW_TAP_TOKEN='' sh "$publish" 1.2.5 "$sums" "$tap" 2>/dev/null; then
    fail "published without a token"
fi
[ "$(git -C "$tap" rev-parse HEAD)" = "$before_local" ] || fail "committed without a token"
[ "$(remote_head)" = "$before" ] || fail "pushed without a token"
ok "refuses without HOMEBREW_TAP_TOKEN"

# 5. YONK_TAP_NO_PUSH=1: commits locally, does not push, needs no token.
YONK_TAP_REMOTE="$remote" YONK_TAP_NO_PUSH=1 sh "$publish" 1.2.5 "$sums" "$tap" 2>/dev/null \
    || fail "no-push run failed"
[ "$(git -C "$tap" log -1 --format=%s)" = "yonk 1.2.5" ] || fail "no-push did not commit"
[ "$(remote_head)" = "$before" ] || fail "no-push pushed"
ok "YONK_TAP_NO_PUSH=1 commits without pushing"

# 6. A later run pushes the commit left by the no-push run.
run 1.2.5 "$sums" "$tap" 2>/dev/null || fail "push of an earlier commit failed"
[ "$(git --git-dir="$remote" log -1 --format=%s main)" = "yonk 1.2.5" ] || fail "earlier commit not pushed"
ok "pushes a commit an earlier run left unpushed"

# 7. Bad arguments and bad branch names fail.
if run 1.2.6 "$sums" 2>/dev/null; then fail "accepted two arguments"; fi
if run 1.2.6 "$sums" "$work/nope" 2>/dev/null; then fail "accepted a missing tap dir"; fi
if YONK_TAP_BRANCH='--force' run 1.2.6 "$sums" "$tap" 2>/dev/null; then fail "accepted branch --force"; fi
ok "rejects bad arguments"

# 8. A non-fast-forward push (tap moved on) fails rather than forcing.
other="$work/other"
git clone --quiet "$remote" "$other"
printf 'x\n' >>"$other/README.md"
git -C "$other" -c user.name=t -c user.email=t@t commit --quiet -am moved
git -C "$other" push --quiet origin main
moved=$(remote_head)
if run 1.2.7 "$sums" "$tap" 2>/dev/null; then fail "pushed over a moved tap"; fi
[ "$(remote_head)" = "$moved" ] || fail "remote rewritten"
ok "fails, without forcing, when the tap moved on"
