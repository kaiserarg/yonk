#!/usr/bin/env bash
# The quick check while you work: fmt, clippy on everything (so every test still compiles), and the
# tests that belong to the files you changed. Everything runs once, when the change lands.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

echo "== cargo fmt";    cargo fmt --all -- --check
echo "== cargo clippy"; cargo clippy --workspace --all-targets --locked -- -D warnings

base="$(git merge-base HEAD origin/main)"
changed="$( (git diff --name-only --diff-filter=d "$base"; git ls-files --full-name --others --exclude-standard "$(git rev-parse --show-toplevel)") | sort -u)"
filters=() own=() core='' cli=''
while IFS= read -r f; do
  case "$f" in
    crates/*/tests/*/*) ;;                      # fixtures and helpers: the full gate covers them
    crates/*/tests/*.rs)
      crate="${f#crates/}"; crate="${crate%%/*}"; stem="$(basename "$f" .rs)"
      if grep -qF "path = \"tests/$stem.rs\"" "crates/$crate/Cargo.toml" || [ ! -f "crates/$crate/tests/suite.rs" ]; then
        own+=("$crate:$stem")                   # a test program of its own
      else
        filters+=("$stem::")                    # a module of the crate's tests/suite.rs
      fi ;;
    crates/*/src/*.rs)
      stem="$(basename "$f" .rs)"
      [ "$stem" != mod ] || stem="$(basename "$(dirname "$f")")"
      case "$stem" in lib | main | test_support) ;; *) filters+=("$stem::") ;; esac ;;
  esac
  case "$f" in
    crates/yonk-core/src/*) core=1 ;;
    crates/yonk/src/*) cli=1 ;;
  esac
done <<<"$changed"

if [ "${#filters[@]}" -gt 0 ]; then
  echo "== cargo test: ${filters[*]}"
  # A new test file joins the suite when suite.rs is newer than the last build.
  for s in crates/*/tests/suite.rs; do [ ! -f "$s" ] || touch "$s"; done
  cargo test --workspace --locked -- "${filters[@]}"
fi
for t in ${own[@]+"${own[@]}"}; do
  echo "== cargo test: $t"; cargo test -p "${t%%:*}" --locked --test "${t#*:}"
done
if [ -n "$cli" ]; then
  echo "== command docs"
  cargo test -p yonk --locked --lib agent_docs
  cargo test -p yonk --locked --test cli_docs
fi
[ -z "$core" ] || { echo "== cargo doc"; RUSTDOCFLAGS='-D warnings' cargo doc -p yonk-core --no-deps --locked; }
# The saved bench runs' tests. Deleted and moved-away files count too.
if { ! git diff --quiet --no-renames "$base" -- bench/runs || [ -n "$(git ls-files --others --exclude-standard -- bench/runs)" ]; }; then
  echo "== bench runs"; python3 -m unittest discover -s bench/runs -q
  for f in bench/runs/*/test*.py; do [ ! -f "$f" ] || python3 "$f" -q; done
fi
# The verify Action's tests, which also read its guide.
va=(verify-action docs/guides/verify-any-ci.md)
if { ! git diff --quiet --no-renames "$base" -- "${va[@]}" || [ -n "$(git ls-files --others --exclude-standard -- "${va[@]}")" ]; }; then
  echo "== verify-action"
  cargo build -p yonk --locked
  bin="${CARGO_TARGET_DIR:-target}/debug/yonk"; [[ "$bin" == /* ]] || bin="$PWD/$bin"
  out="$(YONK_BIN="$bin" python3 -m unittest discover -s verify-action -q 2>&1)" || { echo "$out"; exit 1; }
  echo "$out"
  if grep -q '^OK (.*skipped=' <<<"$out"; then echo "verify-action: a test was skipped" >&2; exit 1; fi
fi
if grep -q '^scripts/ci/' <<<"$changed"; then echo "== scripts"; python3 -m unittest discover -s scripts/ci -q; fi
echo "fast-gate: OK (everything else runs when the change lands)"
