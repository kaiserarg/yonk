#!/usr/bin/env bash
# Scripted fake agent: import string and add count_punct().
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


insert_after("textutil.py", "import re\n", "import string\n")
append("textutil.py", """

def count_punct(s):
    return sum(1 for c in s if c in string.punctuation)
""")
write("test_punct.py", """import unittest

import textutil


class TestPunct(unittest.TestCase):
    def test_count(self):
        self.assertEqual(textutil.count_punct("a, b! c?"), 3)
""")
PY
