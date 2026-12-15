#!/usr/bin/env bash
# Run every example through `git merge-file` and `yonk merge` and print the
# conflict counts side by side.
#
#   bash examples/run.sh              # uses `yonk` from PATH (or ./target/*/yonk)
#   YONK=/path/to/yonk bash examples/run.sh
#
# Exits 1 if any example does not show "git conflicts, Yonk is clean".
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(dirname "$here")"

yonk="${YONK:-}"
if [ -z "$yonk" ]; then
  if command -v yonk >/dev/null 2>&1; then
    yonk="yonk"
  elif [ -x "$root/target/release/yonk" ]; then
    yonk="$root/target/release/yonk"
  elif [ -x "$root/target/debug/yonk" ]; then
    yonk="$root/target/debug/yonk"
  else
    echo "yonk not found: install it, run 'cargo build -p yonk', or set YONK=/path/to/yonk" >&2
    exit 2
  fi
fi

# Demo merges are not real merges: keep them out of `yonk stats`.
export YONK_STATS=0

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

count() { grep -c '^<<<<<<<' "$1" || true; }

status=0
printf '%-28s %14s %15s\n' example "git conflicts" "yonk conflicts"
# Merge one file: `merge_one <base> <ours> <theirs> <path> <out-dir>`
# prints "<git conflicts> <yonk conflicts>". <path> is the file's path in the
# repo (git's %P), which picks the structured merge for package.json and the
# like.
merge_one() {
  local b="$1" o="$2" t="$3" path="$4" out="$5"
  local file
  file="$(basename "$path")"
  mkdir -p "$out"
  # git merge-file overwrites its first argument, so merge copies.
  cp "$o" "$out/git-$file"
  git merge-file -L ours -L base -L theirs \
    "$out/git-$file" "$b" "$t" >/dev/null 2>&1 || true
  "$yonk" merge -o "$out/yonk-$file" "$b" "$o" "$t" "$path" </dev/null >&2 || true
  echo "$(count "$out/git-$file") $(count "$out/yonk-$file")"
}

for dir in "$here"/*/; do
  name="$(basename "$dir")"
  g=0
  y=0
  if [ -d "$dir/base" ]; then
    # Several files, laid out as base/<path>, ours/<path>, theirs/<path>.
    found=0
    while IFS= read -r rel; do
      found=1
      read -r fg fy < <(merge_one "$dir/base/$rel" "$dir/ours/$rel" \
        "$dir/theirs/$rel" "$rel" "$tmp/$name/$(dirname "$rel")")
      g=$((g + fg))
      y=$((y + fy))
    done < <(cd "$dir/base" && find . -type f | sed 's|^\./||' | LC_ALL=C sort)
    [ "$found" -eq 1 ] || continue
  else
    # One file: base.<ext>, ours.<ext>, theirs.<ext>.
    base="$(ls "$dir" | grep '^base\.' | head -n1)" || continue
    ext="${base#base}"
    read -r g y < <(merge_one "$dir/base$ext" "$dir/ours$ext" \
      "$dir/theirs$ext" "$name$ext" "$tmp/$name")
  fi
  printf '%-28s %14s %15s\n' "$name" "$g" "$y"
  if [ "$g" -eq 0 ] || [ "$y" -ne 0 ]; then status=1; fi
done
exit "$status"
