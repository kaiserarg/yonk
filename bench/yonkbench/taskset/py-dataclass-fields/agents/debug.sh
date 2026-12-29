#!/usr/bin/env bash
# Scripted fake agent: add the debug field and log_level().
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


insert_after("settings.py", "    port: int = 8080\n", "    debug: bool = False\n")
append("settings.py", """
    def log_level(self):
        return "DEBUG" if self.debug else "INFO"
""")
write("test_debug.py", "import unittest\n\nfrom settings import Settings\n\n\nclass T(unittest.TestCase):\n"
      "    def test_level(self):\n        self.assertEqual(Settings(debug=True).log_level(), 'DEBUG')\n")
PY
