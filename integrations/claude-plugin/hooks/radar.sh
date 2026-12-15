#!/bin/sh
# Yonk radar: print the live claims on this repository's claim board so the
# agent sees what other agents are editing. Silent (and always exit 0) when
# yonk is not installed, the directory is not a git repository, or nobody
# holds a claim, so it never blocks or slows a session.
command -v yonk >/dev/null 2>&1 || exit 0
claims=$(yonk who 2>/dev/null) || exit 0
[ -z "$claims" ] && exit 0
[ "$claims" = "no live claims" ] && exit 0
echo "Yonk radar: live claims on this repo (path::symbol, agent, branch, expiry)."
echo "Avoid editing these; claim your own targets with yonk claim before editing."
echo "$claims"
exit 0
