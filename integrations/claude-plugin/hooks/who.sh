#!/bin/sh
# Yonk per-edit radar (PreToolUse): pass Claude Code's hook payload to
# `yonk who --from-hook`, which tells Claude about live claims other agents
# hold on the file it is about to edit. It never blocks the edit, and it is
# silent (exit 0) when yonk is not installed or nobody else holds a claim.
command -v yonk >/dev/null 2>&1 || exit 0
yonk who --from-hook 2>/dev/null
exit 0
