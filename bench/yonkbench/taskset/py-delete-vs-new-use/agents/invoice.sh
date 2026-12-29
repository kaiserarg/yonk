#!/usr/bin/env bash
# Scripted fake agent: add invoice.py using orders.legacy_total.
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


write("invoice.py", "from orders import legacy_total\n\n\ndef invoice_line(lines):\n"
      "    return f'Amount due: {legacy_total(lines)}'\n")
write("test_invoice.py", "import unittest\n\nimport invoice\n\n\nclass T(unittest.TestCase):\n"
      "    def test_line(self):\n        self.assertEqual(invoice.invoice_line([(1, 5)]), 'Amount due: 5')\n")
PY
