#!/usr/bin/env bash
# Token-savings benchmark: clone the five public benchmark repos at the
# commits of bench/latest.json (the 1,500-merge run) and measure them with
# tokens.mjs. Method and results: docs/bench/TOKENS.md.
#
#   bench/tokens/run.sh [--work DIR] [--out FILE] [--yonk PATH] [tokens.mjs args...]
#
#   --work DIR   clones (default bench/work/repos, git-ignored; reused, so a
#                rerun is offline)
#   --out FILE   default bench/tokens/results.json
#   --yonk PATH  the yonk binary (default: $YONK_BIN, else `cargo build --release`)
#
# Only the clone touches the network, and `npm ci` the first time. Needs git,
# node 18+ and npm.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
work="$root/bench/work/repos"
out="$here/results.json"
yonk="${YONK_BIN:-}"
extra=()

while [ $# -gt 0 ]; do
  case "$1" in
    --work) work="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --yonk) yonk="$2"; shift 2 ;;
    -h|--help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) extra+=("$1"); shift ;;
  esac
done

if [ -z "$yonk" ]; then
  (cd "$root" && cargo build --release -p yonk --quiet)
  yonk="$root/target/release/yonk"
fi
[ -d "$here/node_modules" ] || (cd "$here" && npm ci --no-audit --no-fund --silent)

# name, url, commit: the repos and pinned commits of bench/latest.json.
repos=(
  "expressjs/express https://github.com/expressjs/express 43fca52d28a422c8be48fd489cbd4f2d6152bab6"
  "pallets/flask https://github.com/pallets/flask 49943b5a94413a530761350f04e896f76e8d620e"
  "chartjs/Chart.js https://github.com/chartjs/Chart.js 027cc91d6ef936d545bb4eb630aecf298240c02a"
  "nestjs/nest https://github.com/nestjs/nest bfebc75880b4b90f7e869a3bf3e691a6a1986783"
  "prometheus/prometheus https://github.com/prometheus/prometheus d1b193ef81573662daefb7d03f52f08eb9f25d11"
)

mkdir -p "$work"
dirs=()
for r in "${repos[@]}"; do
  read -r name url commit <<<"$r"
  dir="$work/${name//\//-}"
  if [ ! -d "$dir/.git" ]; then
    echo "== cloning $name" >&2
    git clone --quiet --no-tags --single-branch "$url" "$dir"
  fi
  git -C "$dir" -c advice.detachedHead=false checkout --quiet --force --detach "$commit"
  dirs+=(--repo "$dir")
done

node "$here/tokens.mjs" --yonk "$yonk" "${dirs[@]}" --out "$out" ${extra[@]+"${extra[@]}"}
echo "wrote $out" >&2
