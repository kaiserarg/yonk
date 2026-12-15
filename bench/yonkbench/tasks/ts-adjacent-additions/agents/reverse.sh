#!/usr/bin/env bash
# Scripted fake agent: append reverse() to strings.ts.
set -euo pipefail
printf '\nexport function reverse(s: string): string {\n  return s.split("").reverse().join("");\n}\n' >> strings.ts
