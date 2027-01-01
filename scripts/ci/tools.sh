#!/usr/bin/env bash
# The tests outside Cargo: the npm wrapper, the site, the verify Action, the bench tools and these scripts.
#   YONK_BIN=<a built yonk> bash scripts/ci/tools.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
bin="${YONK_BIN:-$PWD/target/debug/yonk}"
[ -x "$bin" ] || { echo "tools: build yonk first (cargo build -p yonk)" >&2; exit 1; }
export YONK_BIN="$bin"

echo "== scripts";      python3 -m unittest discover -s scripts/ci -q
echo "== npm wrapper";  node --test npm/test/*.test.mjs
echo "== site";         python3 site/test_site.py
# A skipped test is an error: it would be the one with the real program.
echo "== verify-action"
out="$(python3 -m unittest discover -s verify-action -q 2>&1)" || { echo "$out"; exit 1; }
echo "$out"
if grep -q '^OK (.*skipped=' <<<"$out"; then echo "verify-action: a test was skipped" >&2; exit 1; fi
for folder in agent-prs smoke landing main-breaks main-breaks/second main-breaks/third main-breaks/fourth queue-sizes runs; do
  echo "== bench/$folder"; python3 -m unittest discover -s "bench/$folder" -q
done
# Saved bench runs: a folder's name has hyphens, so discover doesn't look in it.
for f in bench/runs/*/test*.py; do [ ! -f "$f" ] || { echo "== $f"; python3 "$f" -q; }; done
echo "tools: OK"
