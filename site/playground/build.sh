#!/usr/bin/env bash
# Build the playground's WebAssembly bundle into site/playground/pkg/.
#
#   bash site/playground/build.sh
#
# Needs: rustup target wasm32-unknown-unknown, clang (with the wasm32
# backend), and wasm-bindgen-cli at the same version as the wasm-bindgen
# crate in Cargo.lock (`cargo install wasm-bindgen-cli --version <v> --locked`).
#
# The tree-sitter runtime and grammars are C, and wasm32-unknown-unknown has
# no libc: they compile against the headers tree-sitter-language ships and
# link the minimal libc in crates/yonk-wasm/libc/ (see its README.md).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
cd "$root"

target=wasm32-unknown-unknown
profile="${PROFILE:-release}"

if command -v rustup >/dev/null && ! rustup target list --installed | grep -qx "$target"; then
  rustup target add "$target"
fi

tsl="$(cargo metadata --format-version 1 --locked |
  python3 -c 'import json,sys,os
m = json.load(sys.stdin)
print(next(os.path.dirname(p["manifest_path"]) for p in m["packages"] if p["name"] == "tree-sitter-language"))')"
[ -d "$tsl/wasm/include" ] || { echo "build.sh: no wasm headers in $tsl" >&2; exit 1; }
libc="$root/crates/yonk-wasm/libc"

want="$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"/\1/p')"
have="$(wasm-bindgen --version 2>/dev/null | awk '{print $2}' || true)"
if [ "$have" != "$want" ]; then
  echo "build.sh: need wasm-bindgen-cli $want (found: ${have:-none})" >&2
  echo "  cargo install wasm-bindgen-cli --version $want --locked" >&2
  exit 1
fi

# Keep the target_features section wasm-bindgen reads; it strips the rest.
export CARGO_PROFILE_RELEASE_STRIP=false
export CFLAGS_wasm32_unknown_unknown="-isystem $tsl/wasm/include"
cargo build -p yonk-wasm --target "$target" --profile "$profile" --locked \
  --config "target.$target.tree-sitter-language.wasm-headers=\"$tsl/wasm/include\"" \
  --config "target.$target.tree-sitter-language.wasm-src=\"$libc\""

dir="$profile"; [ "$profile" = dev ] && dir=debug
wasm="${CARGO_TARGET_DIR:-$root/target}/$target/$dir/yonk_wasm.wasm"
# A C symbol the libc lacks would link as an import and fail at load time.
if command -v node >/dev/null; then
  node -e '
    const m = new WebAssembly.Module(require("fs").readFileSync(process.argv[1]));
    const bad = WebAssembly.Module.imports(m).filter((i) => !i.name.startsWith("__wbg") && !i.name.startsWith("__wbindgen"));
    if (bad.length) { console.error("build.sh: unresolved C symbols:", bad.map((i) => i.name).join(", ")); process.exit(1); }
  ' "$wasm"
fi
wasm-bindgen --target web --no-typescript --out-dir "$here/pkg" \
  "$wasm"
if command -v wasm-opt >/dev/null; then
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int \
    -o "$here/pkg/yonk_wasm_bg.wasm" "$here/pkg/yonk_wasm_bg.wasm"
fi
echo "built $here/pkg ($(du -h "$here/pkg/yonk_wasm_bg.wasm" | cut -f1) wasm)"
