#!/usr/bin/env bash
# Scripted fake agent: add units.cm_to_in().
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


append("units.py", "\n\ndef cm_to_in(cm):\n    return cm / 2.54\n")
write("test_inches.py", "import unittest\n\nimport units\n\n\nclass T(unittest.TestCase):\n"
      "    def test_in(self):\n        self.assertAlmostEqual(units.cm_to_in(2.54), 1.0)\n")
PY
