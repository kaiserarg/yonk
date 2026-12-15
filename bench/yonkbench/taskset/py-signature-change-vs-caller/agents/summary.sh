#!/usr/bin/env bash
# Scripted fake agent: add summary() calling fmt(total) at the end of money.py.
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


append("money.py", """

def summary(items):
    return "Total: " + fmt(total(items))
""")
write("test_summary.py", "import unittest\n\nimport money\n\n\nclass T(unittest.TestCase):\n"
      "    def test_summary(self):\n        self.assertEqual(money.summary([('a', 1)]), 'Total: $1.00')\n")
PY
