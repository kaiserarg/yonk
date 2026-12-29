#!/usr/bin/env bash
# Scripted fake agent: add User.admin and isAdmin().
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


insert_after("user.ts", "  name: string;\n", "  admin?: boolean;\n")
append("user.ts", '\nexport function isAdmin(u: User): boolean {\n  return u.admin === true;\n}\n')
write("admin.test.ts", 'import { test } from "node:test";\nimport assert from "node:assert/strict";\n'
      'import { isAdmin } from "./user.ts";\n\ntest("isAdmin", () => {\n'
      '  assert.equal(isAdmin({ id: 1, name: "a", admin: true }), true);\n});\n')
PY
