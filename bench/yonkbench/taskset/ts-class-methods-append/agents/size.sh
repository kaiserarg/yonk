#!/usr/bin/env bash
# Scripted fake agent: add Stack.size and a test.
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


s = read("stack.ts")
i = s.rindex("}\n")
write("stack.ts", s[:i] + "\n  get size(): number {\n    return this.items.length;\n  }\n" + s[i:])
append("stack.test.ts", '\ntest("size", () => {\n  const s = new Stack<string>();\n  s.push("a");\n'
       '  s.push("b");\n  assert.equal(s.size, 2);\n});\n')
PY
