#!/usr/bin/env bash
# Scripted fake agent: reject lines without '=' in parse_line().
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


insert_before("parse.py", '    key, _, value = line.partition("=")', '    if "=" not in line:\n        raise ValueError(f"no = in {line!r}")\n')
write("test_nokey.py", "import unittest\n\nfrom parse import parse_line\n\n\nclass T(unittest.TestCase):\n"
      "    def test_nokey(self):\n        with self.assertRaises(ValueError):\n            parse_line('abc')\n")
PY
