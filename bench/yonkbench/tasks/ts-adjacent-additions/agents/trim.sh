#!/usr/bin/env bash
# Scripted fake agent: append trim() to strings.ts.
set -euo pipefail
printf '\nexport function trim(s: string): string {\n  return s.trim();\n}\n' >> strings.ts
