#!/usr/bin/env bash
# Scripted fake agent: import sort and add Sorted().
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


insert_after("words.go", '\t"strings"\n', '\t"sort"\n')
append("words.go", "\n// Sorted returns a sorted copy of ws.\nfunc Sorted(ws []string) []string {\n"
       "\tout := append([]string(nil), ws...)\n\tsort.Strings(out)\n\treturn out\n}\n")
write("sorted_test.go", 'package words\n\nimport "testing"\n\nfunc TestSorted(t *testing.T) {\n'
      '\tif got := Sorted([]string{"b", "a"}); got[0] != "a" {\n\t\tt.Fatal(got)\n\t}\n}\n')
PY
