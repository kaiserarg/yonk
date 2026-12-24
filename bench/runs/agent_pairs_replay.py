#!/usr/bin/env python3
"""Replay the whole agent-PR corpus, pairs included, with bench/run.sh
(bead yonk-9pd6z). `bench/run.sh --corpus` reads only the `[[merge]]` entries
of bench/agent-prs/corpus.toml; most conflicts are in its `[[pair]]` entries.

    python3 -I bench/runs/agent_pairs_replay.py corpus --out FILE [--corpus FILE]
        Write a corpus with only `[[merge]]` entries: the old ones as they
        are, then every pair as a merge of the repo `<owner>/<name>+pairs`.
        One config then gives one table with one total. Offline.

    python3 -I bench/runs/agent_pairs_replay.py prepare --config FILE --work WORK --only REPO
        Clone REPO without file contents into WORK/repos/<slug>, where
        bench/run.sh finds and reuses it, fetch the listed commits in one go
        and, for a `+pairs` repo, create the synthetic merge commits. Heads that
        can't be fetched and merge-bases that differ from the recorded `base`
        go to WORK/<slug>.prepare.json; a pair without its heads stays listed,
        so `yonk bench` reports it as skipped.

    python3 -I bench/runs/agent_pairs_replay.py strip WORK
        Remove every comparison with a human merge from WORK's
        `*-pairs*.bench.json`: no human made these merges.

    python3 -I bench/runs/agent_pairs_replay.py extract --config FILE --work WORK --only REPO
        --yonk PATH [--weave PATH] [--mergiraf PATH] [--jobs N]
        Merge again, per tool, every merge in which git or the tool left a
        conflict, and save each such file's base, ours, theirs and result
        under WORK/extract/<slug>/<merge>/ for a hand check. A tool whose
        conflicted files are not the ones in the bench record is listed under
        `mismatches` in WORK/extract/<slug>/index.json.

    python3 -I bench/runs/agent_pairs_replay.py sample DIR
        List the clean results to check by hand in a run directory: per tool
        every file `yonk check` flags and the 30 others with the lowest
        sha256(tool+merge+path) (all of them for a tool with at most 60).

    python3 -I bench/runs/agent_pairs_replay.py report DIR
        Print the tables of the write-up from a run directory: per tool over
        all entries, merges, pairs and code files, the hand checks of
        DIR/checks.json, and the files a rival merges and Yonk leaves, by the
        reason `--why` gave.

    python3 -I bench/runs/agent_pairs_replay.py compare OFF ON
        Compare Yonk's own results (`*-pairs.bench.json`) in two directories,
        two builds over the same merges: a table per repo and in total, then
        every file whose conflict status changed and every merge whose hunks
        or clean text changed. Fails if the two did not replay the same merges
        with the same git conflicts.

    python3 -I bench/runs/agent_pairs_replay.py trees --config FILE --work WORK --only REPO
        --off PATH --on PATH [--jobs N]
        Merge every pair of REPO with two Yonk builds through `git merge-tree`
        and print, as JSON, each pair whose result tree differs and the paths
        that do. `compare` can't see a file both builds merge cleanly to
        different texts when neither is git's text; this can.

The synthetic commit of a pair has the two heads as parents, git's empty tree
(there is no recorded result), a fixed author and date, and the repo and both
PR numbers in its message, so its sha is known without a clone, is the same on
every machine, and differs for two pairs with the same heads.

Only `prepare`, and git's lazy blob fetch in `extract` and `trees`, touch the network.
Tests: python3 -m unittest discover -s bench/runs
"""

import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import threading
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
CORPUS = os.path.join(ROOT, "bench", "agent-prs", "corpus.toml")
SUFFIX = "+pairs"
EMPTY_TREE = "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
WHO = "yonk-bench <bench@yonk.invalid> 1700000000 +0000"
TOOLS = ("yonk", "weave", "mergiraf")


def slug(name):
    # As in bench/aggregate.py.
    return re.sub(r"[^A-Za-z0-9._-]", "-", name)


def git(repo, *args, env=None, check=True, data=None):
    p = subprocess.run(["git", "-C", repo, *args], input=data, capture_output=True,
                       env={**os.environ, "GIT_TERMINAL_PROMPT": "0", **(env or {})})
    if check and p.returncode != 0:
        raise RuntimeError(f"git {' '.join(args[:3])}: {p.stderr.decode(errors='replace').strip()}")
    return p


def out(repo, *args, **kw):
    return git(repo, *args, **kw).stdout.decode().strip()


def commit_body(repo, prs, parents):
    """The synthetic merge commit of a pair, as git stores it."""
    lines = [f"tree {EMPTY_TREE}", *(f"parent {p}" for p in parents),
             f"author {WHO}", f"committer {WHO}", "",
             f"Pair {repo} #{prs[0]} #{prs[1]}", ""]
    return "\n".join(lines).encode()


def commit_id(body):
    return hashlib.sha1(b"commit %d\0" % len(body) + body).hexdigest()


def pair_entry(p):
    """A `[[pair]]` of the corpus as a `[[merge]]` bench/aggregate.py reads."""
    return {
        "repo": p["repo"] + SUFFIX,
        "url": f"https://github.com/{p['repo']}",
        "lang": p["lang"],
        "kind": "merge",
        "pr": p["prs"][1],
        "merge": commit_id(commit_body(p["repo"], p["prs"], p["parents"])),
        "parents": p["parents"],
        "base": p["base"],
        "prs": p["prs"],
        "agents": p["agents"],
        "git_conflicts": p["git_conflicts"],
    }


def toml_value(v):
    # Strings, ints and lists of them: JSON's spelling is valid TOML here.
    return json.dumps(v, ensure_ascii=False)


def write_corpus(src, dest):
    with open(src, "rb") as f:
        doc = tomllib.load(f)
    entries = doc.get("merge", []) + [pair_entry(p) for p in doc.get("pair", [])]
    with open(dest, "w", encoding="utf-8") as f:
        f.write("# Generated by bench/runs/agent_pairs_replay.py corpus from bench/agent-prs/corpus.toml.\n")
        for e in entries:
            f.write("\n[[merge]]\n" + "".join(f"{k} = {toml_value(v)}\n" for k, v in e.items()))
    return entries


def load(config, repo):
    with open(config, "rb") as f:
        entries = [m for m in tomllib.load(f)["merge"] if m["repo"] == repo]
    if not entries:
        raise SystemExit(f"{config}: no merge of {repo}")
    return entries


def present(repo, shas):
    """Which of `shas` the clone has. One local listing: asking a partial clone
    for a commit it lacks fetches it alone, or scans every pack (10 s each)."""
    got = out(repo, "cat-file", "--batch-all-objects", "--unordered", "--batch-check=%(objectname)")
    return set(shas).intersection(got.split("\n"))


def prefetch(clone, commits):
    """Fetch the file contents of `commits` the partial clone lacks, in one
    go. Left to git, every merge fetches a few alone, and the thousand small
    packs that leaves slow every later git command."""
    p = git(clone, "rev-list", "--objects", "--no-object-names", "--missing=print", "--no-walk", "--stdin",
            data="\n".join(commits).encode(), check=False)
    want = [line[1:] for line in p.stdout.split(b"\n") if line.startswith(b"?")]
    for i in range(0, len(want), 100_000):
        # As git's own lazy fetch does it (promisor-remote.c). What fails here is still fetched lazily.
        git(clone, "-c", "fetch.negotiationAlgorithm=noop", "fetch", "--quiet", "origin", "--no-tags",
            "--no-write-fetch-head", "--recurse-submodules=no", "--filter=blob:none", "--stdin",
            data=b"\n".join(want[i:i + 100_000]) + b"\n", check=False)
    return len(want)


def prepare(entries, work, url=None):
    name = entries[0]["repo"]
    pairs = name.endswith(SUFFIX)
    url = url or entries[0].get("url") or f"https://github.com/{name}"
    clone = os.path.join(work, "repos", slug(name))
    if not os.path.isdir(os.path.join(clone, ".git")):
        os.makedirs(os.path.dirname(clone), exist_ok=True)
        subprocess.run(["git", "clone", "--quiet", "--no-tags", "--single-branch", "--no-checkout",
                        "--filter=blob:none", url, clone], check=True)
    heads = {p for e in entries for p in e["parents"]}
    if not pairs:
        heads |= {e["merge"] for e in entries}
    missing = sorted(heads - present(clone, heads))
    for i in range(0, len(missing), 50):
        batch = missing[i:i + 50]
        if git(clone, "fetch", "--quiet", "--no-tags", "origin", *batch, check=False).returncode:
            for s in batch:
                git(clone, "fetch", "--quiet", "--no-tags", "origin", s, check=False)
    here = present(clone, heads)
    prefetch(clone, sorted((heads & here) | present(clone, {e["base"] for e in entries})))
    report = {"repo": name, "entries": len(entries), "missing": [], "base_differs": []}
    git(clone, "hash-object", "-t", "tree", "-w", "--stdin", data=b"")
    for e in entries:
        prs = e.get("prs") or [e["pr"]]
        if pairs:
            body = commit_body(name[: -len(SUFFIX)], prs, e["parents"])
            # --literally: a missing parent must not stop the commit from existing.
            sha = out(clone, "hash-object", "-t", "commit", "-w", "--literally", "--stdin", data=body)
            if sha != e["merge"]:
                raise RuntimeError(f"{name} {prs}: made {sha}, the corpus says {e['merge']}")
        gone = [p for p in e["parents"] if p not in here]
        if gone:
            report["missing"].append({"prs": prs, "commits": gone})
            continue
        base = git(clone, "merge-base", *e["parents"], check=False).stdout.decode().strip()
        if base != e["base"]:
            report["base_differs"].append({"prs": prs, "recorded": e["base"], "found": base or None})
    with open(os.path.join(work, slug(name) + ".prepare.json"), "w") as f:
        json.dump(report, f, indent=1)
        f.write("\n")
    return report


def strip_bench(doc):
    """Remove the human comparison from one `yonk bench --json` document."""
    doc.pop("human", None)
    s = doc.get("summary", {})
    for k in s:
        if k.endswith("_human"):  # matches_human, removed_differ_human, ...
            s[k] = 0
    for m in doc.get("merges", []):
        m["yonk_matches_human"] = None
        for k in ("human", "removed_vs_human"):
            m.pop(k, None)
        # `clean_diffs` compares git's and the tool's clean files, then both with the human's.
        for d in m.get("clean_diffs") or []:
            for k in [k for k in d if k.endswith("matches_human")]:
                d[k] = None
    return doc


def strip(work):
    n = 0
    for f in sorted(os.listdir(work)):
        if re.search(r"-pairs(@\w+)?\.bench\.json$", f):
            path = os.path.join(work, f)
            with open(path) as fh:
                text = fh.read()
            if not text.strip():
                continue  # the bench failed; its meta file says why
            with open(path, "w") as fh:
                json.dump(strip_bench(json.loads(text)), fh, separators=(",", ":"))
                fh.write("\n")
            n += 1
    return n


def driver_line(tool, a):
    if tool == "yonk":
        return f"'{os.path.abspath(a.yonk)}' merge %O %A %B %P"
    p = subprocess.run(["bash", os.path.join(ROOT, "bench", "tools.sh"), "driver", tool,
                        "--" + tool, getattr(a, tool)], capture_output=True, text=True)
    if p.returncode:
        raise SystemExit(f"{tool}: {p.stdout.strip() or p.stderr.strip()}")
    return p.stdout.strip()


def setup_attributes(yonk, orig, tmp):
    """The root .gitattributes `yonk setup` makes of `orig` (bytes)."""
    repo = tempfile.mkdtemp(dir=tmp)
    git(repo, "init", "--quiet")
    path = os.path.join(repo, ".gitattributes")
    with open(path, "wb") as f:
        f.write(orig)
    subprocess.run([yonk, "setup"], cwd=repo, check=True, capture_output=True)
    with open(path, "rb") as f:
        return f.read()


def attr_tree(wt, yonk, tmp):
    """HEAD's tree with the root .gitattributes as `yonk setup` leaves it."""
    text = setup_attributes(yonk, git(wt, "show", "HEAD:.gitattributes", check=False).stdout, tmp)
    blob = out(wt, "hash-object", "-w", "--stdin", data=text)
    env = {"GIT_INDEX_FILE": os.path.join(tmp, "attr-index")}
    git(wt, "read-tree", "HEAD", env=env)
    git(wt, "update-index", "--add", "--cacheinfo", f"100644,{blob},.gitattributes", env=env)
    return out(wt, "write-tree", "--missing-ok", env=env)


def merge_again(wt, theirs, driver, attrs, hooks):
    """Merge `theirs` with one tool; the conflicted paths."""
    git(wt, "reset", "--hard", "--quiet")
    git(wt, "clean", "-fdxq")
    git(wt, "-c", f"core.hooksPath={hooks}", "-c", "user.name=yonk-bench",
        "-c", "user.email=bench@yonk.invalid", "-c", f"merge.yonk.driver={driver}",
        "merge", "--no-commit", "--no-ff", "--no-verify", "--quiet", theirs, check=False,
        env={"GIT_ATTR_SOURCE": attrs, "YONK_STATS": "0"})
    raw = git(wt, "ls-files", "--unmerged", "-z").stdout.decode().split("\0")
    return {e.split("\t", 1)[1] for e in raw if e}


def save(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)


def extract(entries, work, a):
    name = entries[0]["repo"]
    clone = os.path.join(work, "repos", slug(name))
    dest = os.path.join(work, "extract", slug(name))
    tools = [t for t in TOOLS if getattr(a, t)]
    records = {}
    for t in tools:
        f = os.path.join(work, slug(name) + ("" if t == "yonk" else "@" + t) + ".bench.json")
        with open(f) as fh:
            records[t] = {m["commit"]: m for m in json.load(fh)["merges"]}
    drivers = {t: driver_line(t, a) for t in tools}
    # `git worktree add` and `remove` walk .git/worktrees, so one at a time.
    lock = threading.Lock()

    def one(e):
        files, mismatches = [], []
        recs = {t: records[t].get(e["merge"]) for t in tools}
        want = {t: set(r["yonk_conflicted_files"]) for t, r in recs.items() if r}
        gits = {f for r in recs.values() if r for f in r["git_conflicted_files"]}
        paths = sorted(gits.union(*want.values()))
        if not paths:
            return files, mismatches
        with tempfile.TemporaryDirectory() as tmp:
            # git names the worktree's admin directory after this basename.
            wt, hooks = os.path.join(tmp, "wt-" + e["merge"][:12]), os.path.join(tmp, "hooks")
            os.mkdir(hooks)
            with lock:
                git(clone, "-c", f"core.hooksPath={hooks}", "worktree", "add", "--detach", "--quiet", wt, e["parents"][0])
            try:
                attrs = attr_tree(wt, os.path.abspath(a.yonk), tmp)
                base = out(clone, "merge-base", *e["parents"])
                at = os.path.join(dest, e["merge"][:12])
                sides = [("base", base), ("ours", e["parents"][0]), ("theirs", e["parents"][1])]
                if not name.endswith(SUFFIX):
                    sides.append(("human", e["merge"]))
                for side, rev in sides:
                    for p in paths:
                        got = git(clone, "show", f"{rev}:{p}", check=False)
                        if got.returncode == 0:
                            save(os.path.join(at, side, p), got.stdout)
                for t in want:
                    left = merge_again(wt, e["parents"][1], drivers[t], attrs, hooks)
                    if left != want[t]:
                        mismatches.append({"merge": e["merge"], "tool": t,
                                           "bench": sorted(want[t]), "extract": sorted(left)})
                    for p in paths:
                        full = os.path.join(wt, p)
                        if os.path.isfile(full):
                            with open(full, "rb") as f:
                                save(os.path.join(at, t, p), f.read())
            finally:
                with lock:
                    git(clone, "worktree", "remove", "--force", "--force", wt, check=False)
        for p in paths:
            files.append({"merge": e["merge"], "path": p, "git": p in gits,
                          "conflicted": sorted(t for t in want if p in want[t])})
        return files, mismatches

    index = {"repo": name, "files": [], "mismatches": []}
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        for files, mismatches in pool.map(one, entries):
            index["files"] += files
            index["mismatches"] += mismatches
    os.makedirs(dest, exist_ok=True)
    with open(os.path.join(dest, "index.json"), "w") as f:
        json.dump(index, f, indent=1)
        f.write("\n")
    return index


def load_run(d):
    """Every file of a run directory that git or a tool left conflicted:
    {(merge, path): {repo, git, left: {tools}, caught: {tools}, flagged: {tools}, why}}."""
    with open(os.path.join(d, "corpus.toml"), "rb") as f:
        repo_of = {m["merge"]: m["repo"] for m in tomllib.load(f)["merge"]}
    files = {}
    for f in sorted(os.listdir(d)):
        m = re.fullmatch(r".*?(?:@(\w+))?\.bench\.json", f)
        if not m:
            continue
        tool = m.group(1) or "yonk"
        with open(os.path.join(d, f)) as fh:
            doc = json.load(fh)

        def at(merge, path):
            return files.setdefault((merge, path), {
                "repo": repo_of[merge], "git": False, "left": set(), "caught": set(), "flagged": set(), "why": None})

        for r in doc["merges"]:
            for p in r["git_conflicted_files"]:
                at(r["commit"], p)["git"] = True
            for p in r["yonk_conflicted_files"]:
                at(r["commit"], p)["left"].add(tool)
            for p in r.get("caught_break_files") or []:
                at(r["commit"], p)["caught"].add(tool)
            for w in r.get("why") or []:
                at(r["commit"], w["path"])["why"] = (w["reason"], w.get("detail"))
        for x in doc.get("false_clean_suspects") or []:
            at(x["commit"], x["path"])["flagged"].add(tool)
    return files


def removals(files, tool):
    return {k: x for k, x in files.items() if x["git"] and tool not in x["left"]}


def sample(files, tool, n=30, all_below=60):
    """The removals of `tool` to check by hand, in order: flagged, then by hash."""
    got = removals(files, tool)
    rest = sorted((k for k in got if tool not in got[k]["flagged"]),
                  key=lambda k: hashlib.sha256((tool + k[0] + k[1]).encode()).hexdigest())
    return sorted(k for k in got if tool in got[k]["flagged"]) + (rest if len(got) <= all_below else rest[:n])


def is_code(path):
    return path.endswith((".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".go"))


def tool_rows(files):
    """{scope: {tool: (git, removed, added, caught breaks, flagged)}}. As in
    `yonk bench`, a conflict where git's clean result is broken is a caught
    break, not an added one."""
    scopes = {
        "all": lambda k, x: True,
        "merges": lambda k, x: not x["repo"].endswith(SUFFIX),
        "pairs": lambda k, x: x["repo"].endswith(SUFFIX),
        "code": lambda k, x: is_code(k[1]),
    }
    out_ = {}
    for name, want in scopes.items():
        part = {k: x for k, x in files.items() if want(k, x)}
        out_[name] = {t: (sum(x["git"] for x in part.values()), len(removals(part, t)),
                          sum(not x["git"] and t in x["left"] - x["caught"] for x in part.values()),
                          sum(t in x["caught"] for x in part.values()),
                          sum(t in x["flagged"] for x in removals(part, t).values())) for t in TOOLS}
    return out_


def losses(files, checks=()):
    """The files Yonk leaves and a rival merges, by `--why` reason and detail
    (a structured clash by its format), biggest group first."""
    verdict = {(c["tool"], c["merge"], c["path"]): c["verdict"] for c in checks}
    groups = {}
    for (merge, path), x in sorted(files.items()):
        rivals = [t for t in TOOLS[1:] if x["git"] and "yonk" in x["left"] and t not in x["left"]]
        if not rivals:
            continue
        reason, detail = x["why"] or ("?", None)
        if reason == "structured_clash":
            detail = (detail or "?").split(":")[0]
        elif reason != "same_entity_both_sides":
            detail = None
        g = groups.setdefault((reason, detail), {"files": [], "weave": 0, "mergiraf": 0,
                                                 "right": 0, "false_clean": 0, "unsure": 0})
        g["files"].append((x["repo"], merge, path))
        for t in rivals:
            g[t] += 1
            v = verdict.get((t, merge, path))
            if v:
                g[v] += 1
    return sorted(groups.items(), key=lambda g: (-len(g[1]["files"]), str(g[0])))


def report(d):
    files = load_run(d)
    try:
        with open(os.path.join(d, "checks.json")) as f:
            checks = json.load(f)
    except FileNotFoundError:
        checks = []
    lines = ["| Files | Tool | Git conflicts | Removed | Added over git | Caught breaks | Flagged by `yonk check` |",
             "|---|---|--:|--:|--:|--:|--:|"]
    for scope, row in tool_rows(files).items():
        lines += [f"| {scope} | {t} | {' | '.join(map(str, row[t]))} |" for t in TOOLS]
    lines += ["", "| Tool | Hand-checked files | Number | Right | False clean | Unsure |", "|---|---|--:|--:|--:|--:|"]
    for t in TOOLS:
        flagged = {k for k, x in removals(files, t).items() if t in x["flagged"]}
        chosen = set(sample(files, t)) - flagged
        for name, want in (("flagged by `yonk check`", lambda k: k in flagged),
                           ("picked by hash", lambda k: k in chosen),
                           ("others read", lambda k: k not in flagged | chosen)):
            v = [c["verdict"] for c in checks if c["tool"] == t and want((c["merge"], c["path"]))]
            lines.append(f"| {t} | {name} | {len(v)} | {v.count('right')} | {v.count('false_clean')} | {v.count('unsure')} |")
    lines += ["", "| Why Yonk leaves it | Files | weave merges | Mergiraf merges | Checked right | False clean | Unsure |",
              "|---|--:|--:|--:|--:|--:|--:|"]
    for (reason, detail), g in losses(files, checks):
        name = reason + (f" / {detail}" if detail else "")
        lines.append(f"| {name} | {len(g['files'])} | " + " | ".join(
            str(g[k]) for k in ("weave", "mergiraf", "right", "false_clean", "unsure")) + " |")
    return "\n".join(lines)


def load_pair_runs(d):
    """{slug: {merge: record}} of the Yonk runs over pairs in `d`."""
    runs = {}
    for f in sorted(os.listdir(d)):
        if not f.endswith("-pairs.bench.json"):
            continue
        name = f[: -len(".bench.json")]
        with open(os.path.join(d, name + ".meta.json")) as fh:
            meta = json.load(fh)
        if meta["status"] != "ok":
            raise SystemExit(f"{d}: {name}: {meta['error']}")
        with open(os.path.join(d, f)) as fh:
            doc = json.load(fh)
        if doc["summary"].get("skipped"):
            raise SystemExit(f"{d}: {name}: {doc['summary']['skipped']} merges skipped")
        runs[name] = {m["commit"]: m for m in doc["merges"]}
    # A failed repo may have left only its meta file.
    metas = {f[: -len(".meta.json")] for f in os.listdir(d) if f.endswith("-pairs.meta.json")}
    if not runs or metas != set(runs):
        raise SystemExit(f"{d}: no result for {sorted(metas - set(runs)) or 'any repo'}")
    return runs


def compare(off, on):
    """`(rows, changes)`. A row is `(slug, git, removed off, removed on, added
    off, added on, hunks off, hunks on)`, the last one the total. A change is
    `(slug, merge, path or None, what)`; the path is None where the bench only
    has a number for the whole merge."""
    a, b = load_pair_runs(off), load_pair_runs(on)
    if set(a) != set(b):
        raise SystemExit(f"different repos: {sorted(set(a) ^ set(b))}")
    rows, changes = [], []
    for name in sorted(a):
        if set(a[name]) != set(b[name]):
            raise SystemExit(f"{name}: different merges: {sorted(set(a[name]) ^ set(b[name]))}")
        row = [0] * 7
        for merge, x in a[name].items():
            y = b[name][merge]
            gits = set(x["git_conflicted_files"])
            if gits != set(y["git_conflicted_files"]):
                raise SystemExit(f"{name} {merge}: git's conflicts differ")
            left = [set(r["yonk_conflicted_files"]) for r in (x, y)]
            for i, n in enumerate((len(gits), len(gits - left[0]), len(gits - left[1]),
                                   x["conflicts_added"], y["conflicts_added"], x["yonk_hunks"], y["yonk_hunks"])):
                row[i] += n
            changes += [(name, merge, p, "conflict to clean") for p in sorted(left[0] - left[1])]
            changes += [(name, merge, p, "clean to conflict") for p in sorted(left[1] - left[0])]
            if x["yonk_hunks"] != y["yonk_hunks"]:
                changes.append((name, merge, None, f"hunks {x['yonk_hunks']} to {y['yonk_hunks']}"))
            diffs = [{d["path"]: d for d in r.get("clean_diffs") or []} for r in (x, y)]
            changes += [(name, merge, p, "clean text") for p in sorted(set(diffs[0]) | set(diffs[1]))
                        if diffs[0].get(p) != diffs[1].get(p)]
        rows.append((name, *row))
    rows.append(("total", *(sum(r[i] for r in rows) for i in range(1, 8))))
    return rows, changes


def compare_report(off, on):
    rows, changes = compare(off, on)
    lines = ["| Repo | Git conflicts | Removed, off | Removed, on | Added, off | Added, on | Hunks left, off | Hunks left, on |",
             "|---|--:|--:|--:|--:|--:|--:|--:|"]
    lines += ["| " + " | ".join(map(str, r)) + " |" for r in rows]
    lines += ["", "| Repo | Merge | File | Off to on |", "|---|---|---|---|"]
    lines += [f"| {name} | `{merge[:12]}` | {f'`{path}`' if path else '(whole merge)'} | {what} |"
              for name, merge, path, what in changes] or ["| none | | | |"]
    return "\n".join(lines)


def merge_tree(clone, yonk, parents):
    """`(tree, conflicted paths)` of merging `parents` with one Yonk build."""
    driver = f"{shlex.quote(os.path.abspath(yonk))} merge --marker-size %L %O %A %B %P"
    r = git(clone, "-c", "merge.default=yonk", "-c", f"merge.yonk.driver={driver}", "merge-tree", "--write-tree",
            "--name-only", "--no-messages", "-z", *parents, check=False, env={"YONK_STATS": "0"})
    if r.returncode not in (0, 1):
        raise RuntimeError(f"git merge-tree: {r.stderr.decode(errors='replace').strip()}")
    tree, *paths = r.stdout.decode().split("\0")
    return tree, sorted(p for p in paths if p)


def trees(entries, work, off, on, jobs=1):
    clone = os.path.join(work, "repos", slug(entries[0]["repo"]))
    for y in (off, on):
        if not os.access(y, os.X_OK):  # git would report every file as conflicted
            raise SystemExit(f"{y}: not an executable")

    def one(e):
        (a, left_off), (b, left_on) = (merge_tree(clone, y, e["parents"]) for y in (off, on))
        if (a, left_off) == (b, left_on):
            return None
        # -z as in merge_tree: without it git quotes a path that isn't ASCII.
        paths = {p for p in out(clone, "diff-tree", "-r", "-z", "--name-only", a, b).split("\0") if p}
        return {"merge": e["merge"], "paths": sorted(paths | (set(left_off) ^ set(left_on))),
                "conflicted_off": left_off, "conflicted_on": left_on}

    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        changed = [r for r in pool.map(one, entries) if r]
    return {"repo": entries[0]["repo"], "pairs": len(entries), "changed": changed}


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("corpus")
    p.add_argument("--out", required=True)
    p.add_argument("--corpus", default=CORPUS)
    for c in ("prepare", "extract"):
        p = sub.add_parser(c)
        p.add_argument("--config", required=True)
        p.add_argument("--work", required=True)
        p.add_argument("--only", required=True)
        if c == "extract":
            p.add_argument("--yonk", required=True)
            p.add_argument("--weave")
            p.add_argument("--mergiraf")
            p.add_argument("--jobs", type=int, default=3)
    p = sub.add_parser("strip")
    p.add_argument("work")
    for c in ("sample", "report"):
        sub.add_parser(c).add_argument("dir")
    p = sub.add_parser("trees")
    for o in ("--config", "--work", "--only", "--off", "--on"):
        p.add_argument(o, required=True)
    p.add_argument("--jobs", type=int, default=1)
    p = sub.add_parser("compare")
    p.add_argument("off")
    p.add_argument("on")
    a = ap.parse_args(argv)
    if a.cmd == "corpus":
        print(f"wrote {a.out}: {len(write_corpus(a.corpus, a.out))} merges")
    elif a.cmd == "prepare":
        r = prepare(load(a.config, a.only), a.work)
        print(f"{a.only}: {r['entries']} entries, {len(r['missing'])} missing, {len(r['base_differs'])} other base")
    elif a.cmd == "strip":
        print(f"stripped {strip(a.work)} files")
    elif a.cmd == "report":
        print(report(a.dir))
    elif a.cmd == "trees":
        print(json.dumps(trees(load(a.config, a.only), a.work, a.off, a.on, a.jobs)))
    elif a.cmd == "compare":
        print(compare_report(a.off, a.on))
    elif a.cmd == "sample":
        files = load_run(a.dir)
        for t in TOOLS:
            for k in sample(files, t):
                print("\t".join([t, "flagged" if t in files[k]["flagged"] else "sample", files[k]["repo"], *k]))
    else:
        i = extract(load(a.config, a.only), a.work, a)
        print(f"{a.only}: {len(i['files'])} files, {len(i['mismatches'])} mismatches")
        return 1 if i["mismatches"] else 0
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
