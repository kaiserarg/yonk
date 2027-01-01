#!/usr/bin/env bash
# Readies a throwaway cloud machine on which several agents build at once. It is quick once done, and
# leaves the checkout unchanged. Anywhere else it does nothing: it changes the machine's cargo settings.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ "${CLAUDE_CODE_REMOTE:-}" == true ]] || exit 0

# The Rust version that the checks use: an older one passes what its newer lints refuse.
keep="$HOME/.yonk-build"
mkdir -p "$keep"
exec 9>"$keep/setup.lock"
flock 9
v="$(sed -n 's|.*dtolnay/rust-toolchain@\([0-9][0-9.]*\).*|\1|p' .github/workflows/landing.yml | head -n 1)"
if [[ "$(rustc --version 2>/dev/null)" != "rustc $v "* ]]; then
  rustup toolchain install "$v" --profile minimal --component clippy,rustfmt >&2
  rustup default "$v" >&2
fi
# Two full builds at once don't fit in memory, so the big compiles take turns (rustc_slot.py). The
# wrapper lives outside the checkout, which is removed when its work has landed.
for f in rustc-slot.sh rustc_slot.py; do
  cmp -s "scripts/ci/$f" "$keep/$f" && continue
  cp "scripts/ci/$f" "$keep/$f.$$" && chmod 755 "$keep/$f.$$" && mv "$keep/$f.$$" "$keep/$f"
done
config="${CARGO_HOME:-$HOME/.cargo}/config.toml"
mkdir -p "$(dirname "$config")"
if ! grep -qs rustc-wrapper "$config"; then
  if grep -qs '^\[build\]' "$config"; then
    echo "setup: $config has a [build] section; add rustc-wrapper = \"$keep/rustc-slot.sh\" to it" >&2
    exit 1
  fi
  printf '\n[build]\nrustc-wrapper = "%s"\n' "$keep/rustc-slot.sh" >>"$config"
fi
# Without debug info, a folder that is built in takes 11 GB and not 16, and builds as fast.
grep -qs '^\[profile\.dev\]' "$config" || printf '\n[profile.dev]\ndebug = 0\n' >>"$config"
flock -u 9

# A checkout that has builds when this runs is about to land, and these caches are half of its size.
rm -rf target/debug/incremental target/*/debug/incremental
