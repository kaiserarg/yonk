#!/usr/bin/env bash
# Scripted fake agent: add the workers field and is_parallel().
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


insert_after("settings.py", "    port: int = 8080\n", "    workers: int = 4\n")
append("settings.py", """
    def is_parallel(self):
        return self.workers > 1
""")
write("test_workers.py", "import unittest\n\nfrom settings import Settings\n\n\nclass T(unittest.TestCase):\n"
      "    def test_parallel(self):\n        self.assertFalse(Settings(workers=1).is_parallel())\n")
PY
