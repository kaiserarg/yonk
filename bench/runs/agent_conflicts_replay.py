#!/usr/bin/env python3
"""Merge again, with each tool, every file git leaves conflicted in the agent-PR
corpus (bead yonk-2f8rn). Minutes instead of the hours of the full bench, but it
does not see conflicts a tool adds over git, and it runs no `yonk check`.

    python3 -I bench/runs/agent_pairs_replay.py corpus --out CORPUS
    python3 -I bench/runs/agent_conflicts_replay.py --config CORPUS --work WORK
        --yonk PATH --weave PATH --mergiraf PATH --out FILE [--only REPO,REPO] [--jobs N]

Per repo (`owner/name` or `owner/name+pairs`; all by default): `prepare` of
agent_pairs_replay.py clones it into WORK, or reuses the clone; `git merge-tree`
names the conflicted files of each entry; build() of bench/conflicts/replay.py
copies the files both sides changed into a small repo under WORK/tiny; and
merge_tiny() merges ours<-theirs there once per tool. FILE lists each conflicted
file, the tools that leave it, and the sha256 of every clean result.

Mergiraf gets 60 seconds a file instead of its default 10, which big JSON files
can reach on a slow machine. Only `prepare` and git's lazy fetch use the network.
Tests: python3 -m unittest discover -s bench/runs
"""

import argparse
import concurrent.futures
import hashlib
import importlib.util
import json
import os
import sys
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location(
    "conflicts_replay", os.path.join(os.path.dirname(HERE), "conflicts", "replay.py"))
tiny = importlib.util.module_from_spec(spec)
sys.modules["conflicts_replay"] = tiny
spec.loader.exec_module(tiny)
pairs = tiny.bench


def conflicted(clone, entry):
    """The files git leaves conflicted when it merges theirs into ours."""
    ours, theirs = entry["parents"]
    p = pairs.git(clone, f"--attr-source={ours}", "merge-tree", "--write-tree", "--name-only",
                  "--no-messages", "-z", ours, theirs, check=False)
    if p.returncode not in (0, 1):
        raise RuntimeError(f"{entry['merge'][:12]}: {p.stderr.decode(errors='replace').strip()}")
    return sorted(set(filter(None, p.stdout.decode().split("\0")[1:]))) if p.returncode else []


def replay(clone, work, entry, drivers, yonk):
    """The records of one entry, one per conflicted file."""
    paths = conflicted(clone, entry)
    if not paths:
        return []
    dest = os.path.join(work, "tiny", pairs.slug(entry["repo"]), entry["merge"][:12])
    if not os.path.isdir(dest):
        tiny.build(clone, entry, paths, dest)
    with open(os.path.join(dest, "entry.json")) as f:
        if json.load(f)["git_clean"]:
            raise RuntimeError(f"{entry['merge'][:12]}: git merges some of its files cleanly in the small repo")
    got = {t: tiny.merge_tiny(os.path.join(dest, "repo"), tiny.ORDERS[0], paths, d, yonk) for t, d in drivers.items()}
    return [{"repo": entry["repo"], "merge": entry["merge"], "path": p,
             "left": [t for t in drivers if got[t][p][0]],
             "sha256": {t: hashlib.sha256(got[t][p][1] or b"").hexdigest() for t in drivers if not got[t][p][0]}}
            for p in paths]


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    for name in ("config", "work", "yonk", "weave", "mergiraf", "out"):
        ap.add_argument("--" + name, required=True)
    ap.add_argument("--only")
    ap.add_argument("--jobs", type=int, default=2)
    a = ap.parse_args(argv)
    with open(a.config, "rb") as f:
        entries = tomllib.load(f)["merge"]
    only = a.only.split(",") if a.only else list(dict.fromkeys(e["repo"] for e in entries))
    drivers = {t: pairs.driver_line(t, a) for t in pairs.TOOLS}
    drivers["mergiraf"] += " -t 60000"
    files = []
    for repo in only:
        mine = pairs.load(a.config, repo)
        pairs.prepare(mine, a.work)
        clone = os.path.join(a.work, "repos", pairs.slug(repo))
        with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
            for got in pool.map(lambda e: replay(clone, a.work, e, drivers, os.path.abspath(a.yonk)), mine):
                files += got
        print(f"{repo}: {len(mine)} entries", file=sys.stderr)
    with open(a.out, "w", encoding="utf-8") as f:
        json.dump({"files": files}, f, indent=1, ensure_ascii=False)
        f.write("\n")
    for t in drivers:
        print(f"{t}: {sum(t not in x['left'] for x in files)} of {len(files)} removed")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
