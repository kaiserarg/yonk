#!/usr/bin/env bash
# Scripted fake agent: rename net() to net_price() in every current caller.
set -euo pipefail
perl -pi -e 's/\bnet\(/net_price(/g; s/import net$/import net_price/' ./*.py
