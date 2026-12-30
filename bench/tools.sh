#!/usr/bin/env bash
# Locate the merge tools of the head-to-head benchmark (bead yonk-slg.7) and
# print how bench/run.sh runs each one.
#
#   bench/tools.sh driver TOOL [--weave PATH] [--mergiraf PATH]
#       Print TOOL's git merge-driver command line, the CMD of
#       `yonk bench --driver CMD` (bench/external.rs placeholders:
#       %O %A %B %P %L). Exits 0 when the tool is found, 3 with a one-line
#       note on stdout when it is not installed, 2 on a bad argument.
#   bench/tools.sh driver-timeout TOOL [--weave PATH] [--mergiraf PATH]
#       Print the `yonk bench --driver-timeout` seconds TOOL's run needs, or
#       nothing when the default will do. Same exit statuses as `driver`.
#   bench/tools.sh version TOOL [--weave PATH] [--mergiraf PATH]
#       Print the tool's `--version` line (or "unknown").
#   bench/tools.sh install mergiraf [--root DIR]
#       Install the pinned mergiraf into DIR/bin (default: $HOME/.local) and
#       print the binary's path. Tries the prebuilt codeberg.org release
#       first (override the URL with $MERGIRAF_URL); when that download fails
#       (e.g. a sandbox whose proxy blocks codeberg.org with HTTP 403), falls
#       back to `cargo install --locked mergiraf --version <pin> --root DIR`
#       from crates.io. A pinned binary already in DIR/bin is reused. Exits 1
#       when both routes fail. Setup only: needs network, never run by
#       bench/run.sh.
#
# TOOL is one of:
#   git       the baseline: every `yonk bench` run replays plain git too, so it
#             needs no driver (`driver git` prints nothing and exits 0)
#   yonk      Yonk's own engine (no driver; bench/run.sh runs plain `yonk bench`)
#   weave     weave-driver, from --weave PATH, else `weave-driver` on PATH
#   mergiraf  mergiraf, from --mergiraf PATH, else `mergiraf` on PATH
#
# A tool that is not installed is never a failure: bench/run.sh skips it and
# writes the note into the results.
#
# Installing the competitors (versions pinned for the head-to-head run; the
# version that actually ran is recorded in the results from `version`):
#   mergiraf 0.20.0  `bench/tools.sh install mergiraf` (codeberg.org prebuilt
#                    binary, else cargo install --locked mergiraf --version 0.20.0)
#   weave v0.7.1     https://github.com/Ataraxy-Labs/weave/releases (prebuilt
#                    binaries; the merge driver is the `weave-driver` binary), or:
#                    cargo install --locked --git https://github.com/Ataraxy-Labs/weave \
#                      --tag v0.7.1 weave-driver
# Then pass --mergiraf/--weave to bench/run.sh, or put the binaries on PATH.
#
# Driver lines (from each tool's own git setup instructions, minus the
# placeholders `yonk bench --driver` does not expand, %S %X %Y, which only
# label conflict markers):
#   mergiraf merge --git %O %A %B -p %P -l %L --timeout 60000
#
# Mergiraf stops a structured merge after 10 s by default and returns git's
# line merge, so its result would depend on how busy the machine is. The bench
# gives it 60 s (`--timeout` is in milliseconds), and `yonk bench` 90 s, so
# Mergiraf's own limit is the one that is reached.
#   weave-driver %O %A %B %L %P
set -euo pipefail

usage() { sed -n '2,54p' "$0" | sed 's/^# \{0,1\}//'; }

[ $# -ge 2 ] || { usage >&2; exit 2; }
cmd="$1" tool="$2"
shift 2
weave="" mergiraf="" root="${HOME:-.}/.local"
while [ $# -gt 0 ]; do
  case "$1" in
    --weave) weave="${2:-}"; shift 2 ;;
    --mergiraf) mergiraf="${2:-}"; shift 2 ;;
    --root) root="${2:-}"; shift 2 ;;
    *) echo "tools.sh: unknown argument: $1" >&2; exit 2 ;;
  esac
done

MERGIRAF_PIN=0.20.0
MERGIRAF_TIMEOUT_SECS=60
# `yonk bench`'s own per-file limit for mergiraf: longer than mergiraf's.
MERGIRAF_DRIVER_TIMEOUT_SECS=90

# `install mergiraf`: see the usage above. Progress goes to stderr; stdout
# is the installed binary's path only.
install_mergiraf() {
  [ -n "$root" ] || { echo "tools.sh: --root needs a directory" >&2; exit 2; }
  mkdir -p "$root/bin"
  root="$(cd "$root" && pwd)"
  local dest="$root/bin/mergiraf"
  pinned() { [ -x "$1" ] && "$1" --version 2>/dev/null | head -n 1 | grep -qF "$MERGIRAF_PIN"; }
  if pinned "$dest"; then
    echo "mergiraf $MERGIRAF_PIN already installed" >&2
    echo "$dest"; return 0
  fi
  local arch os url tmp found
  arch="$(uname -m 2>/dev/null || echo unknown)"
  case "$(uname -s 2>/dev/null)" in
    Linux) os=unknown-linux-gnu ;;
    Darwin) os=apple-darwin ;;
    *) os=unknown ;;
  esac
  url="${MERGIRAF_URL:-https://codeberg.org/mergiraf/mergiraf/releases/download/v$MERGIRAF_PIN/mergiraf_$arch-$os.tar.gz}"
  tmp="$(mktemp -d)"
  echo "downloading $url" >&2
  if curl -fsSL --max-time 120 -o "$tmp/mergiraf.tar.gz" "$url" \
     && mkdir "$tmp/x" && tar -xzf "$tmp/mergiraf.tar.gz" -C "$tmp/x" \
     && found="$(find "$tmp/x" -type f -name mergiraf | head -n 1)" && [ -n "$found" ] \
     && chmod +x "$found" && pinned "$found"; then
    cp "$found" "$dest"
    rm -rf "$tmp"
    echo "$dest"; return 0
  fi
  rm -rf "$tmp"
  echo "prebuilt mergiraf unavailable (codeberg.org unreachable or no binary for $arch-$os); falling back to crates.io" >&2
  if ! command -v cargo >/dev/null 2>&1; then
    echo "tools.sh: cannot install mergiraf: the download failed and cargo is not on PATH" >&2
    exit 1
  fi
  echo "cargo install --locked mergiraf --version $MERGIRAF_PIN --root $root" >&2
  if cargo install --locked mergiraf --version "$MERGIRAF_PIN" --root "$root" >&2 && pinned "$dest"; then
    echo "$dest"; return 0
  fi
  echo "tools.sh: cannot install mergiraf: cargo install failed" >&2
  exit 1
}

if [ "$cmd" = install ]; then
  case "$tool" in
    mergiraf) install_mergiraf; exit 0 ;;
    *) echo "tools.sh: install supports mergiraf only (see the notes above for weave)" >&2; exit 2 ;;
  esac
fi

# Quote one word for sh -c (the driver line runs through a shell).
q() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }

# Set `bin` to TOOL's binary: an explicit path (must be an executable
# file), else PATH lookup. On a miss, set `note` and leave `bin` empty.
bin="" note=""
find_bin() {
  local explicit="$1" name="$2"
  if [ -n "$explicit" ]; then
    if [ -x "$explicit" ] && [ ! -d "$explicit" ]; then
      bin="$(cd "$(dirname "$explicit")" && pwd)/$(basename "$explicit")"
    else
      note="$name not found at $explicit"
    fi
  else
    bin="$(command -v "$name" 2>/dev/null)" || { bin=""; note="$name is not installed (not on PATH)"; }
  fi
}

case "$tool" in
  git|yonk) ;;
  weave) find_bin "$weave" weave-driver ;;
  mergiraf) find_bin "$mergiraf" mergiraf ;;
  *) echo "tools.sh: unknown tool: $tool (one of git, yonk, weave, mergiraf)" >&2; exit 2 ;;
esac
if [ -n "$note" ]; then
  echo "skipped: $note"
  exit 3
fi

case "$cmd" in
  driver)
    case "$tool" in
      git|yonk) ;;
      weave) echo "$(q "$bin") %O %A %B %L %P" ;;
      mergiraf) echo "$(q "$bin") merge --git %O %A %B -p %P -l %L --timeout $((MERGIRAF_TIMEOUT_SECS * 1000))" ;;
    esac
    ;;
  driver-timeout)
    case "$tool" in
      mergiraf) echo "$MERGIRAF_DRIVER_TIMEOUT_SECS" ;;
    esac
    ;;
  version)
    case "$tool" in
      git) git --version 2>/dev/null || echo unknown ;;
      yonk) echo "built-in" ;;
      *) v="$("$bin" --version 2>/dev/null | head -n 1)" || v=""; echo "${v:-unknown}" ;;
    esac
    ;;
  *) echo "tools.sh: unknown command: $cmd (driver, driver-timeout, version or install)" >&2; exit 2 ;;
esac
