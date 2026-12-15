#!/usr/bin/env bash
# Scripted fake agent: add Counter.Reset() right after Inc().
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


insert_after("counter.go", "\tc.n++\n}\n", "\n// Reset sets the count to zero.\nfunc (c *Counter) Reset() {\n\tc.n = 0\n}\n")
write("reset_test.go", 'package counter\n\nimport "testing"\n\nfunc TestReset(t *testing.T) {\n'
      '\tvar c Counter\n\tc.Inc()\n\tc.Reset()\n\tif c.Value() != 0 {\n\t\tt.Fatal(c.Value())\n\t}\n}\n')
PY
