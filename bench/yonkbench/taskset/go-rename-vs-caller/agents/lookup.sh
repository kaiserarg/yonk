#!/usr/bin/env bash
# Scripted fake agent: add lookup.go calling Parse.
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


write("lookup.go", 'package conf\n\n// Lookup returns the value of key in s.\n'
      'func Lookup(s, key string) (string, bool) {\n\tv, ok := Parse(s)[key]\n\treturn v, ok\n}\n')
write("lookup_test.go", 'package conf\n\nimport "testing"\n\nfunc TestLookup(t *testing.T) {\n'
      '\tif v, ok := Lookup("a=1", "a"); !ok || v != "1" {\n\t\tt.Fatal(v)\n\t}\n}\n')
PY
