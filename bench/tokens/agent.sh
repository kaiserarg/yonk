#!/usr/bin/env bash
# Agent token benchmark: git against Yonk for status, log -20, a recent
# commit's diff, orient, and a conflict read and resolve. Clones public repos
# at the commits pinned in bench/latest.json (the same set as run.sh), runs
# `yonk bench tokens` on them, and regenerates docs/AGENT_TOKENS.md from
# bench/tokens/agent-tokens.json.
#
#   bench/tokens/agent.sh [--work DIR] [--yonk PATH]
#
#   --work DIR   clones (default bench/work/repos, git-ignored; reused, so a
#                rerun is offline)
#   --yonk PATH  the yonk binary (default: $YONK_BIN, else `cargo build --release`)
#
# Only the clone touches the network. Needs git. Checks out the pinned
# commits in the clones (they are the benchmark's own).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
work="$root/bench/work/repos"
yonk="${YONK_BIN:-}"

while [ $# -gt 0 ]; do
  case "$1" in
    --work) work="$2"; shift 2 ;;
    --yonk) yonk="$2"; shift 2 ;;
    -h|--help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "agent.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done

if [ -z "$yonk" ]; then
  (cd "$root" && cargo build --release -p yonk --quiet)
  yonk="$root/target/release/yonk"
fi

# name, url, commit: TypeScript/JavaScript and Python repos of bench/latest.json.
repos=(
  "expressjs/express https://github.com/expressjs/express 43fca52d28a422c8be48fd489cbd4f2d6152bab6"
  "pallets/flask https://github.com/pallets/flask 49943b5a94413a530761350f04e896f76e8d620e"
  "nestjs/nest https://github.com/nestjs/nest bfebc75880b4b90f7e869a3bf3e691a6a1986783"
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
  dirs+=("$dir")
done

"$yonk" bench tokens "${dirs[@]}" --json >"$here/agent-tokens.json"
"$yonk" bench tokens --markdown "$here/agent-tokens.json" >"$root/docs/AGENT_TOKENS.md"
echo "wrote bench/tokens/agent-tokens.json and docs/AGENT_TOKENS.md" >&2
