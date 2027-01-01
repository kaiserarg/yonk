#!/usr/bin/env bash
# A RUSTC_WRAPPER for a machine with several builds at once: `yonk`'s own crates and test suites
# compile through rustc_slot.py, which lets only a few of them run at once.
# Every other crate, the bindings included, is small and starts right away.
# It must be bash: dash drops variables whose name has a hyphen, such as the
# CARGO_BIN_EXE_<name> that tests read with `env!`.
prev=
for a in "$@"; do
  if [ "$prev" = --crate-name ]; then
    case "$a" in
      yonk | yonk_core | suite) command -v python3 >/dev/null 2>&1 && exec python3 -I "${0%/*}/rustc_slot.py" "$@" ;;
    esac
    break
  fi
  prev="$a"
done
exec "$@"
