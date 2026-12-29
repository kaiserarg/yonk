#!/usr/bin/env python3
"""Rebuild the tables of bench/main-breaks/README.md from data/. Offline.

    python3 -I report.py           write the tables between the README's marks
    python3 -I report.py --check   exit 1 if they are not up to date
"""

import argparse
import collections
import json
import os
import sys
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
START, END = "<!-- tables:start (report.py writes this part) -->", "<!-- tables:end -->"
CAUSES = {"two_changes": "Two changes that don't fit together", "single_bad_change": "One bad change",
          "config": "Configuration, CI, lint rule or dependency list", "external_dependency": "Something outside the repo changed",
          "generated_file": "Stale generated file", "flaky_test": "Flaky test", "numeric_threshold": "Numeric limit",
          "unclear": "No reason given or not provable", "not_a_break": "Not a break"}
GROUPS = ("repair", "revert")


def slug(repo):
    return repo.replace("/", "-")


def read_toml(path):
    with open(path, "rb") as f:
        return tomllib.load(f)


def read_json(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def load(root=HERE):
    """Everything the tables need: the config, the hand-written files, and per
    repo the saved candidates, sample and checks."""
    data = os.path.join(root, "data")
    cfg = read_toml(os.path.join(root, "repos.toml"))
    repos = {}
    for r in cfg["repo"]:
        d = os.path.join(data, slug(r["name"]))
        repos[r["name"]] = {k: read_json(os.path.join(d, k + ".json")) for k in ("candidates", "sample", "checks")}
    return {"config": cfg, "repos": repos,
            "verdicts": read_toml(os.path.join(data, "verdicts.toml")).get("candidate", []),
            "outcomes": {o["candidate"]: o for o in read_toml(os.path.join(data, "outcomes.toml")).get("break", [])},
            "judgements": read_toml(os.path.join(data, "judgements.toml")).get("finding", [])}


def outcome(check, note):
    """One of error, flagged, conflict, missed. A run that failed is an error,
    whatever the note says: it is never a miss."""
    if check["status"] != "ok":
        return "error"
    if note["flagged"]:
        return "flagged"
    return "conflict" if note.get("conflict") else "missed"


def kept(d):
    return [v for v in d["verdicts"] if v["cause"] == "two_changes"]


def wider(d):
    return [v for v in d["verdicts"] if v.get("two_changes")]


def outcomes_of(d, verdicts):
    checks = {b["candidate"]: b for r in d["repos"].values() for b in r["checks"]["breaks"]}
    return [(v, outcome(checks[v["sha"]], d["outcomes"][v["sha"]])) for v in verdicts]


def share(n, total):
    return f"{n}/{total}" + (f" ({100 * n / total:.0f}%)" if total else "")


def table(head, rows, right_from=1):
    align = ["---" if i < right_from else "--:" for i in range(len(head))]
    return ["| " + " | ".join(head) + " |", "|" + "|".join(align) + "|",
            *("| " + " | ".join(str(c) for c in r) + " |" for r in rows)]


def breaks_table(d):
    keys = ("flagged", "conflict", "missed", "error")
    count = collections.Counter((v["repo"], o) for v, o in outcomes_of(d, kept(d)))
    rows, total = [], collections.Counter()
    for repo in d["repos"]:
        row = {k: count[repo, k] for k in keys}
        total.update(row)
        n = sum(row.values())
        rows.append([repo, n, *row.values(), share(row["flagged"], n)])
    n = sum(total.values())
    rows.append(["**All**", n, *(total[k] for k in keys), f"**{share(total['flagged'], n)}**"])
    out = table(["Repo", "Real breaks", "Flagged", "Conflict in that file", "Missed", "Error", "Share flagged"], rows)
    w = collections.Counter(o for _, o in outcomes_of(d, wider(d)))
    more = sum(w.values())
    return out + ["", f"Counting also the {more} breaks where the second half is only a lint rule, a dependency list or a "
                      f"generated file: {share(total['flagged'] + w['flagged'], n + more)} flagged "
                      f"({total['conflict'] + w['conflict']} conflict, {total['missed'] + w['missed']} missed, "
                      f"{total['error'] + w['error']} error)."]


def sample_findings(d):
    """(repo, merge, index, finding) of every sample merge, in saved order."""
    return [(repo, s["merge"], i, f) for repo, r in d["repos"].items()
            for s in r["checks"]["sample"] if s["status"] == "ok" for i, f in enumerate(s["findings"])]


def judged(d):
    return {(j["merge"], j["index"]): j["verdict"] for j in d["judgements"]}


def sample_table(d):
    verdict = judged(d)
    rows, total = [], collections.Counter()
    for repo, r in d["repos"].items():
        row = collections.Counter(merges=len(r["checks"]["sample"]))
        for s in r["checks"]["sample"]:
            if s["status"] != "ok":
                row["error"] += 1
                continue
            stops = [i for i, f in enumerate(s["findings"]) if f["kind"] != "both-edited"]
            row["with"] += bool(stops)
            row["findings"] += len(stops)
            row["wrong"] += sum(verdict[s["merge"], i] == "wrong" for i in stops)
            row["with_wrong"] += any(verdict[s["merge"], i] == "wrong" for i in stops)
            row["both"] += len(s["findings"]) - len(stops)
        total.update(row)
        rows.append([repo] + [row[k] for k in ("merges", "error", "with", "findings", "wrong", "with_wrong", "both")])
    rows.append(["**All**"] + [total[k] for k in ("merges", "error", "with", "findings", "wrong", "with_wrong", "both")])
    ok = total["merges"] - total["error"]
    out = table(["Repo", "Merges", "Error", "Merges that fail the check", "Findings that fail it", "Of those wrong",
                 "Merges failed wrongly", "`both-edited` notes"], rows)
    return out + ["", f"Merges failed by a wrong finding: **{share(total['with_wrong'], ok)}**."]


def kinds_table(d):
    verdict = judged(d)
    count = collections.Counter((f["kind"], verdict[m, i]) for _, m, i, f in sample_findings(d))
    rows = [[f"`{k}`" + (" (does not fail the check)" if k == "both-edited" else ""),
             sum(count[k, v] for v in ("right", "wrong", "unclear")),
             *(count[k, v] for v in ("right", "wrong", "unclear"))] for k in sorted({k for k, _ in count})]
    return table(["Kind of finding", "Number", "Right", "Wrong", "Unclear"], rows or [["none", 0, 0, 0, 0]])


def causes_table(d):
    count = collections.Counter((v["cause"], v["group"]) for v in d["verdicts"])
    real = {g: sum(count[c, g] for c in CAUSES if c != "not_a_break") for g in GROUPS}
    rows = []
    for c, name in CAUSES.items():
        n = [count[c, g] for g in GROUPS]
        rows.append([name, *n, sum(n), "" if c == "not_a_break" else share(sum(n), sum(real.values()))])
    rows.append(["**All read**", *(sum(count[c, g] for c in CAUSES) for g in GROUPS), len(d["verdicts"]), ""])
    more = len(wider(d))
    n = sum(count["two_changes", g] for g in GROUPS) + more
    return table(["Cause", "Repairs", "Reverts", "Both", "Share of real breaks"], rows) + [
        "", f"With the {more} clashes that are filed under a lint rule, a dependency list or a generated file, two "
            f"changes that don't fit together are {share(n, sum(real.values()))} of the real breaks."]


def scan_table(d):
    read = collections.Counter((v["repo"], v["group"]) for v in d["verdicts"])
    rows = []
    for repo, r in d["repos"].items():
        c = r["candidates"]
        rows.append([repo, c["first_parent_commits"], *(sum(c["matched"].values()),),
                     sum(c["dropped"].values()), len(c["repair"]) + len(c["revert"]),
                     sum(read[repo, g] for g in GROUPS),
                     len(c["repair"]) + len(c["revert"]) - sum(read[repo, g] for g in GROUPS)])
    rows.append(["**All**"] + [sum(r[i] for r in rows) for i in range(1, 7)])
    return table(["Repo", "Commits on main", "Message matches", "Dropped by the 48 h rule", "Candidates",
                  "Read", "Not read"], rows)


def link(repo, sha):
    return f"[`{sha[:9]}`](https://github.com/{repo}/commit/{sha})"


def list_table(d):
    rows = []
    for v, o in outcomes_of(d, kept(d)):
        note = d["outcomes"][v["sha"]]
        catch = f"yes, {note['bead']}" if note.get("bead") else "yes" if note.get("catchable") else "no"
        rows.append([v["repo"].split("/")[1], link(v["repo"], v["first"]), link(v["repo"], v["second"]),
                     link(v["repo"], v["repair"]), f"`{v['symbol']}`: {v['reason']}", o, note["why"],
                     "" if o != "missed" else catch])
    return table(["Repo", "First", "Second", "Repair", "What broke", "Result", "Why", "Catchable"], rows, 8)


def render(d):
    parts = [("1. Real breaks: how many `yonk check` flags", breaks_table(d)),
             ("2. Ordinary merges: how often it cries wolf", sample_table(d)),
             (None, kinds_table(d)),
             ("Why main broke", causes_table(d)),
             ("What was scanned and read", scan_table(d)),
             ("Every real break", list_table(d))]
    out = []
    for title, lines in parts:
        out += ([f"## {title}", ""] if title else []) + lines + [""]
    return "\n".join(out).rstrip("\n")


def splice(readme, tables):
    head, rest = readme.split(START, 1)
    return f"{head}{START}\n\n{tables}\n\n{END}{rest.split(END, 1)[1]}"


def main(argv, root=HERE):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args(argv)
    path = os.path.join(root, "README.md")
    with open(path, encoding="utf-8") as f:
        old = f.read()
    new = splice(old, render(load(root)))
    if a.check:
        if new != old:
            print("bench/main-breaks/README.md is not up to date: run report.py", file=sys.stderr)
        return int(new != old)
    with open(path, "w", encoding="utf-8") as f:
        f.write(new)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
