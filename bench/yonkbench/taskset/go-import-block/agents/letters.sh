#!/usr/bin/env bash
# Scripted fake agent: import unicode and add Letters().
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


insert_after("words.go", '\t"strings"\n', '\t"unicode"\n')
append("words.go", "\n// Letters counts the letters in s.\nfunc Letters(s string) int {\n\tn := 0\n"
       "\tfor _, r := range s {\n\t\tif unicode.IsLetter(r) {\n\t\t\tn++\n\t\t}\n\t}\n\treturn n\n}\n")
write("letters_test.go", 'package words\n\nimport "testing"\n\nfunc TestLetters(t *testing.T) {\n'
      '\tif Letters("a1b!") != 2 {\n\t\tt.Fatal("Letters")\n\t}\n}\n')
PY
