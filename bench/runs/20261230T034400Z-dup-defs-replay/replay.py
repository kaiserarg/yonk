#!/usr/bin/env python3
"""Merge every file both sides changed, in every entry of the saved agent-PR
runs, with two yonk binaries, and compare.

    python3 -I replay.py --work WORK --before YONK --after YONK [--only A,B] [--jobs N]

Writes WORK/<slug>.json per repo (kept, so a rerun skips finished repos),
WORK/changed/ with the inputs and both outputs of every file the two binaries
treat differently, then files.tsv and summary.json beside this script.
Only commits, trees and the changed files' blobs are fetched (depth 1).
"""

import argparse
import concurrent.futures
import glob
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
RUNS = os.path.dirname(HERE)
SOURCES = ("agent-prs-19-full-*", "20261225T164533Z-agent-prs-19-repos")
COLUMNS = ("repo", "kind", "merge", "path", "git", "before", "after", "same_output")


def slug(name):
    return re.sub(r"[^A-Za-z0-9._-]", "-", name)


def git(repo, *args, data=None, check=True):
    env = {**os.environ, "GIT_TERMINAL_PROMPT": "0", "GIT_NO_LAZY_FETCH": "1"}
    p = subprocess.run(["git", "-C", repo, *args], input=data, capture_output=True, env=env)
    if check and p.returncode:
        raise RuntimeError(f"git {' '.join(args[:3])}: {p.stderr.decode(errors='replace').strip()}")
    return p


def entries(runs=RUNS):
    """The entries of the saved runs, by repo."""
    repos = {}
    for pattern in SOURCES:
        for d in sorted(glob.glob(os.path.join(runs, pattern))):
            path = os.path.join(d, "corpus.toml")
            if not os.path.isfile(path):
                continue
            with open(path, "rb") as f:
                for e in tomllib.load(f)["merge"]:
                    name = e["repo"].removesuffix("+pairs")
                    e["kind"] = "pair" if e["repo"] != name else "landed"
                    repos.setdefault(name, []).append(e)
    return repos


def fetch(repo, objects, extra):
    """Fetch `objects`; a batch the server refuses is split until the bad ones are alone."""
    if not objects:
        return
    p = git(repo, "-c", "fetch.negotiationAlgorithm=noop", "fetch", "--quiet", "--no-tags",
            "--no-write-fetch-head", "--recurse-submodules=no", "--filter=blob:none", *extra,
            "--stdin", "origin", data="".join(o + "\n" for o in objects).encode(), check=False)
    if p.returncode and len(objects) > 1:
        fetch(repo, objects[: len(objects) // 2], extra)
        fetch(repo, objects[len(objects) // 2:], extra)


def missing(repo, objects):
    """Which of `objects` the clone lacks. One local listing: asking a partial
    clone for an object it lacks makes it fetch, or die."""
    got = git(repo, "cat-file", "--batch-all-objects", "--unordered", "--batch-check=%(objectname)")
    have = set(got.stdout.decode().split())
    return [o for o in objects if o not in have]


def raw_diff(repo, base, head, renames):
    """{base path or added path: (status, head path, base mode, head mode, base blob, head blob)}."""
    out = git(repo, "diff-tree", "-r", "-z", "--no-commit-id", "-M" if renames else "--no-renames",
              base, head).stdout.decode("utf-8", "surrogateescape").split("\0")
    changes, i = {}, 0
    while i < len(out) - 1:
        old_mode, new_mode, old, new, status = out[i][1:].split()
        path = out[i + 1]
        i += 2
        new_path = path
        if status[0] in "RC":
            new_path = out[i]
            i += 1
        changes[path] = (status[0], new_path, old_mode, new_mode, old, new)
    return changes


def both_changed(ours, theirs):
    """The files git would hand a merge driver, as (path, base, ours, theirs)
    blobs (base None: both added), and the counts of the rest."""
    files, skipped = [], {}

    def skip(why):
        skipped[why] = skipped.get(why, 0) + 1

    for path in sorted(ours.keys() & theirs.keys()):
        a, b = ours[path], theirs[path]
        added = a[0] == "A" and b[0] == "A"
        if "D" in (a[0], b[0]):
            skip("deleted on a side")
        elif not all(m.startswith("100") for m in (a[3], b[3])):
            skip("symlink or submodule")
        elif a[1] != path and b[1] != path and a[1] != b[1]:
            skip("renamed two ways")
        elif a[5] == b[5]:
            skip("same content on both sides")
        elif not added and a[4] in (a[5], b[5]):
            skip("content changed on one side only")
        else:
            name = a[1] if a[1] != path else b[1]
            files.append((name, None if added else a[4], a[5], b[5]))
    return files, skipped


def run(args, cwd):
    try:
        p = subprocess.run(args, cwd=cwd, capture_output=True, timeout=120,
                           env={**os.environ, "YONK_STATS": "0", "YONK_AGENT": "0"})
    except subprocess.TimeoutExpired:
        return "timeout", b""
    return p.returncode, p.stdout


def merge_file(clone, file, binaries, keep):
    path, base, ours, theirs = file
    blobs = [git(clone, "cat-file", "blob", o).stdout if o else b"" for o in (base, ours, theirs)]
    with tempfile.TemporaryDirectory() as tmp:
        for name, data in zip(("base", "ours", "theirs"), blobs):
            with open(os.path.join(tmp, name), "wb") as f:
                f.write(data)
        code, _ = run(["git", "merge-file", "-p", "-q", "ours", "base", "theirs"], tmp)
        verdict = {0: "clean"}.get(code, "conflict" if isinstance(code, int) and 0 < code < 128 else "error")
        results = []
        for binary in binaries:
            out = os.path.join(tmp, "out")
            if os.path.exists(out):
                os.remove(out)
            code, _ = run([binary, "merge", "-o", out, "base", "ours", "theirs", path], tmp)
            data = b""
            if os.path.exists(out):
                with open(out, "rb") as f:
                    data = f.read()
            results.append(({0: "clean", 1: "conflict"}.get(code, f"error {code}"), data))
    before, after = results
    same = before == after
    if not same and keep:
        os.makedirs(keep, exist_ok=True)
        for name, data in zip(("base", "ours", "theirs", "before", "after"), (*blobs, before[1], after[1])):
            with open(os.path.join(keep, name), "wb") as f:
                f.write(data)
        with open(os.path.join(keep, "path"), "w") as f:
            f.write(path + "\n")
    return {"path": path, "git": verdict, "before": before[0], "after": after[0], "same_output": same}


def replay(name, todo, work, binaries, jobs, url=None):
    clone = os.path.join(work, "repos", slug(name))
    if not os.path.isdir(clone):
        os.makedirs(clone)
        git(clone, "init", "--quiet", "--bare")
        git(clone, "remote", "add", "origin", url or f"https://github.com/{name}")
        git(clone, "config", "remote.origin.promisor", "true")
        git(clone, "config", "remote.origin.partialclonefilter", "blob:none")
    commits = sorted({s for e in todo for s in (e["base"], *e["parents"])})
    fetch(clone, missing(clone, commits), ["--depth=1"])
    gone = set(missing(clone, commits))
    report = {"repo": name, "entries": len(todo), "not_replayed": [], "skipped": {}, "files": []}
    ready, blobs = [], set()
    for e in todo:
        lost = [s for s in (e["base"], *e["parents"]) if s in gone]
        if lost or len(e["parents"]) != 2:
            report["not_replayed"].append({"merge": e["merge"], "missing": lost})
            continue
        sides = [raw_diff(clone, e["base"], p, False) for p in e["parents"]]
        ready.append(e)
        # Every blob a side changed, so that rename detection can read them.
        blobs |= {o for s in sides for c in s.values() for o, m in zip(c[4:6], c[2:4]) if m.startswith("1")
                  and m != "160000" and o.strip("0")}
    blobs = sorted(blobs)
    fetch(clone, missing(clone, blobs), [])
    if lost := missing(clone, blobs):
        raise RuntimeError(f"{name}: {len(lost)} blobs could not be fetched")
    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        for e in ready:
            files, skipped = both_changed(*(raw_diff(clone, e["base"], p, True) for p in e["parents"]))
            for why, n in skipped.items():
                report["skipped"][why] = report["skipped"].get(why, 0) + n

            def one(item):
                i, file = item
                keep = os.path.join(work, "changed", slug(name), f"{e['merge'][:12]}-{i}")
                return {"kind": e["kind"], "merge": e["merge"], **merge_file(clone, file, binaries, keep)}

            report["files"] += pool.map(one, enumerate(files))
    return report


def summarize(reports):
    rows, repos = [], {}
    for r in reports:
        for f in r["files"]:
            rows.append({"repo": r["repo"], **f})
        of = r["files"]
        repos[r["repo"]] = {
            "entries": r["entries"],
            "not_replayed": r["not_replayed"],
            "files": len(of),
            "git_clean": sum(f["git"] == "clean" for f in of),
            "newly_conflicting": sum(f["before"] == "clean" and f["after"] == "conflict" for f in of),
            "newly_clean": sum(f["before"] != "clean" and f["after"] == "clean" for f in of),
            "output_differs": sum(not f["same_output"] for f in of),
            "errors": sum(f["before"].startswith("error") or f["after"].startswith("error")
                          or "timeout" in (f["before"], f["after"]) for f in of),
            "skipped": r["skipped"],
        }
    total = {k: sum(v[k] for v in repos.values())
             for k in ("entries", "files", "git_clean", "newly_conflicting", "newly_clean",
                       "output_differs", "errors")}
    total["not_replayed"] = sum(len(v["not_replayed"]) for v in repos.values())
    return rows, {"total": total, "repos": repos}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--work", required=True)
    ap.add_argument("--before", required=True)
    ap.add_argument("--after", required=True)
    ap.add_argument("--only")
    ap.add_argument("--jobs", type=int, default=4)
    a = ap.parse_args()
    work = os.path.abspath(a.work)
    binaries = [os.path.abspath(a.before), os.path.abspath(a.after)]
    todo = entries()
    if a.only:
        todo = {k: todo[k] for k in a.only.split(",")}
    reports, failed = [], []
    for name, of in sorted(todo.items()):
        done = os.path.join(work, slug(name) + ".json")
        if not os.path.isfile(done):
            try:
                report = replay(name, of, work, binaries, a.jobs)
            except RuntimeError as e:
                print(f"{name}: {e}", file=sys.stderr)
                failed.append(name)
                continue
            with open(done, "w") as f:
                json.dump(report, f)
        with open(done) as f:
            reports.append(json.load(f))
        print(name, json.dumps(summarize(reports[-1:])[1]["total"]), flush=True)
    rows, summary = summarize(reports)
    summary["failed"] = failed
    with open(os.path.join(HERE, "files.tsv"), "w", encoding="utf-8", errors="surrogateescape") as f:
        f.write("\t".join(COLUMNS) + "\n")
        for row in rows:
            f.write("\t".join(str(row[c]) for c in COLUMNS) + "\n")
    with open(os.path.join(HERE, "summary.json"), "w") as f:
        json.dump(summary, f, indent=1)
        f.write("\n")


if __name__ == "__main__":
    main()
