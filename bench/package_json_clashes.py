#!/usr/bin/env python3
"""Why does Yonk keep a package.json conflict? (bead yonk-xuf8)

`yonk bench --why` names one key per conflicted file: the first one both
sides changed differently. This lists every such key, for each
`package.json` the run left conflicted, and says why the merge's bump rule
(`crates/yonk-core/src/structured/bump.rs`) does not settle it:

    removed-one-side   one side removed the key, the other changed it
    added-both         both sides added it, with different values
    one-side-lower     a side's version is not above base's (a downgrade)
    operator-only      same version, different operator (`1.1.1` vs `~1.1.1`)
    operator-mismatch  different operators the rule does not pair
    not-semver         a value that is not a plain semver (scripts, arrays)
    bump-rule-settles  both bumped above base: the higher one is taken

It also records how the human merge resolved each key (`ours`, `theirs`,
`removed`, `other`, `?` when the merge's file is not valid JSON) and, per
stage (base, ours, theirs), whether `json.rs` can take the file at all:
`ok`, `escaped-key` (a key with a backslash escape, refused), `layout` (not
written the way npm writes it), `invalid` or `absent`.

The base is `git merge-base` of the two parents, as in the replay when
there is one merge base. An approximation of the Rust rules, for
measurement only. Standard library only; no network.

    package_json_clashes.py REPO WHY.json            # one JSON row per file
    package_json_clashes.py REPO WHY.json --summary  # counts
"""
import json
import re
import subprocess
import sys
from collections import Counter

DEP_SECTIONS = ("dependencies", "devDependencies", "peerDependencies", "optionalDependencies")
MISSING = object()
INVALID = object()
SEMVER = re.compile(r"^([\^~=]?)v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$")
ESCAPED_KEY = re.compile(r'"(?:[^"\\]|\\.)*\\(?:[^"\\]|\\.)*"\s*:')


def git(repo, *args):
    r = subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True)
    return r.stdout if r.returncode == 0 else None


def parse(text):
    if text is None:
        return MISSING
    try:
        return json.loads(text)
    except ValueError:
        return INVALID


def stage_state(text, value):
    if text is None:
        return "absent"
    if value is INVALID:
        return "invalid"
    if ESCAPED_KEY.search(text):
        return "escaped-key"
    npm = any(json.dumps(value, indent=i, ensure_ascii=False) + "\n" == text for i in (2, 4, "\t"))
    return "ok" if npm else "layout"


def clashes(b, o, t, path=()):
    """Every leaf both sides changed differently; objects merge key-wise."""
    if o == t or o == b or t == b:
        return []
    if isinstance(o, dict) and isinstance(t, dict) and (b is MISSING or isinstance(b, dict)):
        base = b if isinstance(b, dict) else {}
        out = []
        for k in list(o) + [k for k in t if k not in o]:
            out += clashes(base.get(k, MISSING), o.get(k, MISSING), t.get(k, MISSING), path + (k,))
        return out
    return [(path, b, o, t)]


def semver(v):
    m = isinstance(v, str) and SEMVER.match(v)
    if not m:
        return None
    pre = m.group(5)
    return m.group(1), (int(m.group(2)), int(m.group(3)), int(m.group(4)), pre is None, pre or "")


def unsettled_because(b, o, t):
    if MISSING in (b, o, t):
        return "added-both" if b is MISSING else "removed-one-side"
    sb, so, st = semver(b), semver(o), semver(t)
    if None in (sb, so, st):
        return "not-semver"
    if not (so[1] > sb[1] and st[1] > sb[1]):
        return "one-side-lower"
    if so[1] == st[1]:
        return "operator-only"
    ops = {so[0], st[0]}
    if len(ops) == 1 or ops in ({"", "^"}, {"", "~"}, {"=", "^"}, {"=", "~"}):
        return "bump-rule-settles"
    return "operator-mismatch"


def human_pick(h, path, o, t):
    if h in (MISSING, INVALID):
        return "?"
    for k in path:
        if not isinstance(h, dict) or k not in h:
            return "removed"
        h = h[k]
    return "ours" if h == o else "theirs" if h == t else "other"


def rows(repo, doc):
    for m in doc.get("merges", []):
        for f in m.get("why") or []:
            path = f["path"]
            if path.rsplit("/", 1)[-1] != "package.json":
                continue
            c = m["commit"]
            p1, p2 = ((git(repo, "rev-parse", f"{c}^{i}") or "").strip() for i in (1, 2))
            bases = (git(repo, "merge-base", p1, p2) or "").split()
            texts = [git(repo, "show", f"{r}:{path}") if r else None for r in (bases[0] if bases else None, p1, p2)]
            b, o, t = (parse(x) for x in texts)
            h = parse(git(repo, "show", f"{c}:{path}"))
            found = [] if INVALID in (b, o, t) else clashes(b, o, t)
            out = lambda v: None if v is MISSING else v
            yield {
                "commit": c[:12],
                "path": path,
                "reason": f["reason"],
                "detail": f["detail"],
                "stages": [stage_state(x, v) for x, v in zip(texts, (b, o, t))],
                "clashes": [
                    {
                        "key": ".".join(p),
                        "base": out(bv),
                        "ours": out(ov),
                        "theirs": out(tv),
                        "why": unsettled_because(bv, ov, tv),
                        "human": human_pick(h, p, ov, tv),
                    }
                    for p, bv, ov, tv in found
                ],
            }


def kind(key):
    if key == "version":
        return "version"
    return "dependency" if key.split(".", 1)[0] in DEP_SECTIONS else "other"


def summary(all_rows):
    files, keys = Counter(), Counter()
    for r in all_rows:
        blocking = sorted({f"{kind(c['key'])}:{c['why']}" for c in r["clashes"] if c["why"] != "bump-rule-settles"})
        refused = "json.rs refuses a stage" if any(s not in ("ok", "absent") for s in r["stages"]) else "key-wise"
        files[(r["reason"], refused, " + ".join(blocking) or "(none)")] += 1
        for c in r["clashes"]:
            keys[(kind(c["key"]), c["why"], c["human"])] += 1
    return {
        "files": [{"n": n, "reason": k[0], "merge": k[1], "blocking": k[2]} for k, n in files.most_common()],
        "keys": [{"n": n, "kind": k[0], "why": k[1], "human": k[2]} for k, n in keys.most_common()],
    }


def main(argv):
    if len(argv) not in (3, 4) or (len(argv) == 4 and argv[3] != "--summary"):
        sys.exit(__doc__)
    with open(argv[2], encoding="utf-8") as fh:
        found = list(rows(argv[1], json.load(fh)))
    json.dump(summary(found) if len(argv) == 4 else found, sys.stdout, indent=1)
    print()


if __name__ == "__main__":
    main(sys.argv)
