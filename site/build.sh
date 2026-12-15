#!/bin/sh
# Build the project site into site/dist/ (or --out DIR). Offline: needs only
# python3 (standard library). See site/README.md.
set -eu
cd "$(dirname "$0")/.."
exec python3 site/build_site.py "$@"
