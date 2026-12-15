#!/usr/bin/env bash
# Scripted fake agent: skip comment lines in parse_line() and parse().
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


insert_after("parse.py", "def parse_line(line):\n", '    if line.lstrip().startswith("#"):\n        return None\n')
replace("parse.py", "return dict(parse_line(line) for line in text.splitlines() if line.strip())",
        "return dict(p for p in map(parse_line, text.splitlines()) if p and p[0])")
write("test_comments.py", "import unittest\n\nfrom parse import parse\n\n\nclass T(unittest.TestCase):\n"
      "    def test_comment(self):\n        self.assertEqual(parse('# x\\na=1'), {'a': '1'})\n")
PY
