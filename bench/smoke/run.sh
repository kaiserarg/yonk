#!/usr/bin/env bash
# Bench smoke: replay the newest merges of a few small pinned repos and fail
# if Yonk adds a conflict over git or a known false clean merge comes back.
#
#   bash bench/smoke/run.sh
#
# Env: YONK=path/to/yonk skips the release build; YONK_SMOKE_CACHE=dir keeps
# the clones (default: $TMPDIR/yonk-bench-smoke, reused between runs).
# Repos, heads, limits and thresholds: bench/smoke/thresholds.toml.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
cache=${YONK_SMOKE_CACHE:-${TMPDIR:-/tmp}/yonk-bench-smoke}

if [ -z "${YONK:-}" ]; then
  cargo build --release --quiet -p yonk --manifest-path "$root/Cargo.toml"
  YONK="$root/target/release/yonk"
fi

out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
mkdir -p "$cache"

repos=$(python3 "$here/check.py" --repos)
results=()
while IFS=$'\t' read -r name url head limit; do
  [ -n "$name" ] || continue
  slug=${name//\//__}
  dir="$cache/$slug"
  if [ ! -d "$dir/.git" ]; then
    echo "smoke: cloning $name" >&2
    git clone --quiet --no-checkout "$url" "$dir"
  fi
  if ! git -C "$dir" cat-file -e "$head^{commit}" 2>/dev/null; then
    git -C "$dir" fetch --quiet origin
  fi
  git -C "$dir" checkout --quiet --force --detach "$head"
  echo "smoke: $name at ${head:0:10}, yonk bench --limit $limit" >&2
  (cd "$dir" && "$YONK" bench --limit "$limit" --json) >"$out/$slug.json"
  results+=("$name=$out/$slug.json")
done <<<"$repos"

python3 "$here/check.py" "${results[@]}"
