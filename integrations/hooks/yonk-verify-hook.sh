#!/bin/sh
# yonk-verify-hook: run the tests a change affects before an agent opens a PR.
#
# Agent mode (default): reads a PreToolUse hook event (JSON) on stdin, the
# shape Claude Code and Codex send. Only commands that publish work are gated:
# `git push`, `gh pr create`, `gh pr ready`, or an MCP `create_pull_request`
# tool. Anything else passes untouched.
#
# `--always`: skip the stdin check and verify now (the git pre-push hook).
#
# Steps: `yonk verify --json` picks the affected tests; when it selects any
# (or the full suite), `yonk verify` runs them. A failure exits 2, which
# blocks the tool call, and the failure goes to stderr, which Claude Code
# and Codex show to the agent. git aborts the push on any non-zero exit.
#
# Set YONK_VERIFY_ARGS (e.g. "--base develop") to pass flags to yonk verify,
# YONK_BIN to use another yonk binary, or YONK_VERIFY_SKIP=1 to bypass
# (say why in the PR).

set -u

always=0
if [ "${1:-}" = "--always" ]; then
    always=1
fi

if [ -n "${YONK_VERIFY_SKIP:-}" ]; then
    echo "yonk-verify-hook: skipped (YONK_VERIFY_SKIP is set)" >&2
    exit 0
fi

if [ "$always" -eq 0 ]; then
    event=$(cat)
    publish='git[[:space:]]+(-C[[:space:]]+[^[:space:]]+[[:space:]]+)?push|gh[[:space:]]+pr[[:space:]]+(create|ready)|create_pull_request'
    if ! printf '%s' "$event" | grep -Eq "$publish"; then
        exit 0
    fi
fi

yonk=${YONK_BIN:-yonk}
if ! command -v "$yonk" >/dev/null 2>&1; then
    echo "yonk-verify-hook: \`$yonk\` is not on PATH, so nothing was verified." >&2
    echo "Install it (npm i -g yonk-cli, or cargo install yonk) to check affected tests before a PR." >&2
    exit 0
fi

tmp=$(mktemp "${TMPDIR:-/tmp}/yonk-verify-hook.XXXXXX") || exit 2
trap 'rm -f "$tmp"' EXIT HUP INT TERM

# 1. Selection. An error here means the affected tests are unknown: block.
# shellcheck disable=SC2086 # YONK_VERIFY_ARGS is split on purpose.
plan=$("$yonk" verify --json ${YONK_VERIFY_ARGS:-} 2>"$tmp")
status=$?
if [ "$status" -ne 0 ]; then
    {
        echo "yonk verify --json failed (exit $status); the affected tests are unknown, so this is blocked."
        cat "$tmp"
        echo "Fix the error above (for another base branch, set YONK_VERIFY_ARGS='--base <ref>')."
    } >&2
    exit 2
fi

field() {
    printf '%s\n' "$plan" | sed -n "s/^[[:space:]]*\"$1\":[[:space:]]*\"\{0,1\}\([^\",]*\)\"\{0,1\},\{0,1\}\$/\1/p" | head -n 1
}
mode=$(field mode)
selected=$(field selected)
total=$(field total_tests)
reason=$(printf '%s\n' "$plan" | sed -n 's/^[[:space:]]*"reason":[[:space:]]*"\(.*\)",\{0,1\}$/\1/p' | head -n 1)

if [ "$mode" = "none" ]; then
    echo "yonk verify: no affected tests (${reason:-nothing to run})" >&2
    exit 0
fi

# 2. Run them. Any mode other than "none" (including one we can't parse)
# runs: skipping a test that would fail is the worse mistake.
# shellcheck disable=SC2086
"$yonk" verify ${YONK_VERIFY_ARGS:-} >"$tmp" 2>&1
status=$?
if [ "$status" -ne 0 ]; then
    {
        echo "yonk verify failed (exit $status): mode ${mode:-unknown}, ${selected:-?} of ${total:-?} test files${reason:+ ($reason)}."
        echo "Fix the failing tests before opening the PR. Last lines of the test output:"
        tail -n 80 "$tmp"
    } >&2
    exit 2
fi
echo "yonk verify: passed (mode ${mode:-unknown}, ${selected:-?} of ${total:-?} test files)" >&2
exit 0
