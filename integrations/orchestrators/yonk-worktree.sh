#!/bin/sh
# yonk-worktree.sh: run once when an orchestrator creates a worktree for an agent.
#
# Registers Yonk's merge driver for the repository the worktree belongs to
# (`yonk setup`: `merge.yonk.*` in git config and Yonk's block in
# `.gitattributes`). Idempotent: a second run changes nothing. Claims nothing,
# touches no network, and prints exactly one line.
#
# Usage: yonk-worktree.sh [DIR]     (DIR defaults to the current directory)
# Env:   YONK_BIN  the yonk executable to run (default: yonk on PATH)
#
# Fails open: if yonk is missing, DIR is not a git repository or setup fails,
# it says so on its one line and exits 0, so it never blocks the orchestrator
# from creating the workspace. Set YONK_WORKTREE_STRICT=1 to exit 1 instead.

dir=${1:-.}
yonk=${YONK_BIN:-yonk}

skip() {
    echo "yonk: skipped merge driver setup in $dir ($1)"
    if [ "${YONK_WORKTREE_STRICT:-}" = "1" ]; then exit 1; fi
    exit 0
}

cd "$dir" 2>/dev/null || skip "no such directory"
top=$(git rev-parse --show-toplevel 2>/dev/null) || skip "not a git repository"
command -v "$yonk" >/dev/null 2>&1 || skip "yonk not found; install it with npm i -g yonk-cli or cargo install yonk"
cd "$top" || skip "cannot enter $top"
"$yonk" setup >/dev/null 2>&1 || skip "yonk setup failed; run it by hand to see why"
echo "yonk: merge driver ready in $top"
