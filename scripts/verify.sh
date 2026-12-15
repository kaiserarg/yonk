#!/usr/bin/env bash
# The gate for every change: CI runs the same checks.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "== agent-prs";    python3 -m unittest discover -s bench/agent-prs -q
echo "== cargo fmt";    cargo fmt --all -- --check
echo "== cargo clippy"; cargo clippy --workspace --all-targets --locked -- -D warnings
echo "== cargo test";   cargo test --workspace --locked
echo "== cargo doc";    RUSTDOCFLAGS='-D warnings' cargo doc -p yonk-core --no-deps --locked
echo "== npm wrapper"
if command -v node >/dev/null; then node --test npm/test/*.test.mjs >/dev/null || node --test npm/test/*.test.mjs
else echo "node not installed; skipping (CI runs it)"; fi
echo "== bench smoke";  python3 -m unittest discover -s bench/smoke -q
echo "== yonkbench";    python3 -m unittest discover -s bench/yonkbench -q   # uses the debug yonk cargo test just built
echo "verify: OK"
