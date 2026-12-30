#!/bin/sh
# Yonk verify anywhere git and yonk run: GitLab CI, Buildkite or your own
# machine. `sh verify.sh --help` lists the flags; the guide is
# docs/guides/verify-any-ci.md. It needs Python 3.
dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd) || exit 1
exec python3 -I "$dir/verify_ci.py" "$@"
