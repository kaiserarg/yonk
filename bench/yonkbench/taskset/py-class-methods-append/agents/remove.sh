#!/usr/bin/env bash
# Scripted fake agent: add Inventory.remove() and its test at the end of each class.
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


append("inventory.py", """
    def remove(self, name, qty=1):
        left = max(0, self.items.get(name, 0) - qty)
        if left:
            self.items[name] = left
        else:
            self.items.pop(name, None)
""")
insert_before("test_inventory.py", "\n\nif __name__", """
    def test_remove(self):
        inv = Inventory()
        inv.add("apple", 2)
        inv.remove("apple")
        self.assertEqual(inv.count("apple"), 1)
        inv.remove("apple", 5)
        self.assertNotIn("apple", inv.items)
""")
PY
