#!/usr/bin/env bash
# Scripted fake agent: import unicodedata and add strip_accents().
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


insert_after("textutil.py", "import re\n", "import unicodedata\n")
append("textutil.py", """

def strip_accents(s):
    norm = unicodedata.normalize("NFKD", s)
    return "".join(c for c in norm if not unicodedata.combining(c))
""")
write("test_accents.py", """import unittest

import textutil


class TestAccents(unittest.TestCase):
    def test_strip(self):
        self.assertEqual(textutil.strip_accents("café"), "cafe")
""")
PY
