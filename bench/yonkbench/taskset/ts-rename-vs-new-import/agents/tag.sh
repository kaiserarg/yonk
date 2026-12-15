#!/usr/bin/env bash
# Scripted fake agent: add tag.ts importing slug.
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


write("tag.ts", 'import { slug } from "./slug.ts";\n\nexport function tagUrl(name: string): string {\n'
      '  return "/t/" + slug(name);\n}\n')
write("tag.test.ts", 'import { test } from "node:test";\nimport assert from "node:assert/strict";\n'
      'import { tagUrl } from "./tag.ts";\n\ntest("tagUrl", () => {\n'
      '  assert.equal(tagUrl("Rust Lang"), "/t/rust-lang");\n});\n')
PY
