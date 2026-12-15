#!/usr/bin/env bash
# Regenerate the launch GIFs in docs/assets/ from the VHS tapes in
# docs/assets/tapes/. Runs offline against a fresh release build of `yonk`.
#
#   bash docs/assets/render.sh               # every tape
#   bash docs/assets/render.sh demo          # just docs/assets/demo.gif
#
# Needs vhs (https://github.com/charmbracelet/vhs) with ttyd and ffmpeg, plus
# cargo, git and python3. Each GIF must stay under 2 MB.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
max_bytes=$((2 * 1024 * 1024))

missing=()
for tool in vhs ttyd ffmpeg cargo git python3; do
  command -v "$tool" >/dev/null 2>&1 || missing+=("$tool")
done
if ((${#missing[@]})); then
  cat >&2 <<MSG
render.sh: missing: ${missing[*]}

Install VHS and what it drives:
  macOS:  brew install vhs            (pulls in ttyd and ffmpeg)
  Linux:  go install github.com/charmbracelet/vhs@latest
          ttyd: a release binary from https://github.com/tsl0922/ttyd/releases
          ffmpeg: your package manager (apt install ffmpeg)
VHS also needs a Chrome or Chromium it can find (or downloads one on first run).
MSG
  exit 1
fi

if (($#)); then
  names=("$@")
else
  names=()
  for tape in docs/assets/tapes/*.tape; do
    names+=("$(basename "$tape" .tape)")
  done
fi

echo "render.sh: building yonk (release)"
cargo build --release --quiet -p yonk
export PATH="$root/target/release:$PATH"
# Plain, reproducible git inside the tapes' throwaway repos.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

status=0
for name in "${names[@]}"; do
  tape="docs/assets/tapes/$name.tape"
  gif="docs/assets/$name.gif"
  if [[ ! -f "$tape" ]]; then
    echo "render.sh: no tape $tape" >&2
    status=1
    continue
  fi
  echo "render.sh: $tape -> $gif"
  vhs "$tape" >/dev/null
  if [[ ! -s "$gif" ]]; then
    echo "render.sh: $tape produced no $gif" >&2
    status=1
    continue
  fi
  size=$(wc -c <"$gif" | tr -d ' ')
  if ((size >= max_bytes)); then
    echo "render.sh: $gif is $size bytes, over the 2 MB limit; lower the tape's Framerate, size or length" >&2
    status=1
  else
    echo "render.sh: $gif ok ($((size / 1024)) KB)"
  fi
done
exit "$status"
