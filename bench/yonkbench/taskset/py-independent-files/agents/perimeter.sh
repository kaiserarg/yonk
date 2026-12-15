#!/usr/bin/env bash
# Scripted fake agent: add geometry.perimeter().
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


append("geometry.py", "\n\ndef perimeter(w, h):\n    return 2 * (w + h)\n")
write("test_perimeter.py", "import unittest\n\nimport geometry\n\n\nclass T(unittest.TestCase):\n"
      "    def test_p(self):\n        self.assertEqual(geometry.perimeter(2, 3), 10)\n")
PY
