#!/usr/bin/env bash
# Scripted fake agent: add Config.TLS and Scheme().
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


insert_after("server.go", "\tPort int\n", "\tTLS  bool\n")
append("server.go", '\n// Scheme returns the URL scheme.\nfunc (c Config) Scheme() string {\n'
       '\tif c.TLS {\n\t\treturn "https"\n\t}\n\treturn "http"\n}\n')
write("tls_test.go", 'package server\n\nimport "testing"\n\nfunc TestScheme(t *testing.T) {\n'
      '\tif (Config{TLS: true}).Scheme() != "https" {\n\t\tt.Fatal("Scheme")\n\t}\n}\n')
PY
