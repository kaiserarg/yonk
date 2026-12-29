#!/bin/sh
# yonk-post-checkout.sh: a git `post-checkout` hook that runs
# yonk-worktree.sh whenever git creates a new worktree.
#
# For orchestrators that create worktrees with `git worktree add` but have
# no setup hook of their own (Claude Squad). Git runs `post-checkout` in the
# new worktree after `git worktree add` (and after `git clone`), passing the
# null object id as the previous HEAD ($1). This hook acts only on that case.
# On an ordinary `git checkout` or `git switch` it exits at once.
#
# Install: copy this file to the repository's hooks directory as
# `post-checkout` and make it executable. Put yonk-worktree.sh next to it, or
# set YONK_WORKTREE_SCRIPT to its path. Linked worktrees share the main
# repository's hooks, so one install covers every worktree created afterwards.
# If the repository already has a post-checkout hook, call this file from it
# with the same three arguments: "$@".
#
# Always exits 0: git makes the hook's exit status the exit status of
# `git worktree add`, and a failed setup must never stop the orchestrator from
# creating the workspace. yonk-worktree.sh prints one line saying what it did.

prev=${1:-}
# Only a new checkout: the previous HEAD is all zeros (SHA-1 or SHA-256).
case "$prev" in
    "" | *[!0]*) exit 0 ;;
esac

script=${YONK_WORKTREE_SCRIPT:-$(dirname "$0")/yonk-worktree.sh}
if [ ! -f "$script" ]; then
    echo "yonk: skipped merge driver setup in $(pwd) (yonk-worktree.sh not found at $script)"
    exit 0
fi

# The hook runs at the top of the new worktree; clear the GIT_* variables git
# may set for hooks so the script resolves this worktree on its own.
(
    unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE YONK_WORKTREE_STRICT
    sh "$script" .
) || true
exit 0
