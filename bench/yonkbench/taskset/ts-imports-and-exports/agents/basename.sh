#!/usr/bin/env bash
# Scripted fake agent: import basename and add fileLabel().
set -euo pipefail
python3 - <<'PY'
def read(p):
    return open(p).read()


def write(p, s):
    open(p, "w").write(s)


def find(p, s, anchor):
    if anchor not in s:
        raise SystemExit(f"{p}: text not found: {anchor!r}")
    return s.index(anchor)


def insert_after(p, anchor, text):
    s = read(p)
    i = find(p, s, anchor) + len(anchor)
    write(p, s[:i] + text + s[i:])


def insert_before(p, anchor, text):
    s = read(p)
    i = find(p, s, anchor)
    write(p, s[:i] + text + s[i:])


def append(p, text):
    write(p, read(p) + text)


def replace(p, old, new):
    s = read(p)
    find(p, s, old)
    write(p, s.replace(old, new))


insert_after("labels.ts", 'import { sep } from "node:path";\n', 'import { basename } from "node:path";\n')
append("labels.ts", '\nexport function fileLabel(path: string): string {\n'
       '  return basename(path).toUpperCase();\n}\n')
write("basename.test.ts", 'import { test } from "node:test";\nimport assert from "node:assert/strict";\n'
      'import { fileLabel } from "./labels.ts";\n\ntest("fileLabel", () => {\n'
      '  assert.equal(fileLabel("/tmp/a.txt"), "A.TXT");\n});\n')
PY
