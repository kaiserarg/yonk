#!/usr/bin/env python3
"""Collect the data behind bench/main-breaks/README.md (bead yonk-z9wn5.5).

One repo at a time, each step written atomically to data/<slug>/:

    python3 -I collect.py scan    --work WORK --only REPO
        Clone REPO (commits and trees, no file contents), walk main's
        first-parent chain and write candidates.json: every commit the rules in
        repos.toml select, in reading order, with the commits of the window
        before it that changed the same files.
    python3 -I collect.py sample  --work WORK --only REPO
        Pick the ordinary merges (sample.json).
    python3 -I collect.py resolve --work WORK --only REPO SHA...
        Print how a merge resolves to a pull request's base and head.
    python3 -I collect.py check   --work WORK --only REPO --yonk PATH --yonk-commit SHA
        Run `yonk check` on every kept break of verdicts.toml and every sample
        merge of REPO, and write checks.json. A check of a branch far behind
        main can take minutes and several GB: run few repos at once. --retry
        runs only what ended in an error before.

Nothing from the cloned repos is checked out, built or run.
Only `scan`, `sample`, `resolve` and `check` touch the network; report.py and
the tests don't.
"""

import argparse
import bisect
import hashlib
import importlib.util
import json
import os
import re
import subprocess
import sys
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
CONFIG = os.path.join(HERE, "repos.toml")
DATA = os.path.join(HERE, "data")
SHA = re.compile(r"^[0-9a-f]{40}$")
MERGE_SUBJECT = re.compile(r"^Merge pull request #(\d+) from ")
SQUASH_SUBJECT = re.compile(r"\(#(\d+)\)\s*$")
# Field marks of `git log`. A message may hold any single control byte (one in
# kubernetes does), so these are long enough not to turn up in one.
START, FIELD = "<<yonk-main-breaks:commit>>", "<<yonk-main-breaks:field>>"
MAX_SAME_FILES = 12  # earlier commits listed per candidate; the count is always whole


def _load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, "..", *path))
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod  # dataclasses look their module up here
    spec.loader.exec_module(mod)
    return mod


agent_prs = _load("mb_agent_prs", "agent-prs", "collect.py")
replay = _load("mb_replay", "runs", "agent_pairs_replay.py")
git, out, slug = replay.git, replay.out, replay.slug


# ------------------------------------------------------------------ files

def config_hash(path=CONFIG):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def load_config(path=CONFIG):
    with open(path, "rb") as f:
        return tomllib.load(f)


def write_json(path, doc):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(doc, f, indent=1, ensure_ascii=False)
        f.write("\n")
    os.replace(tmp, path)


def read_json(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


# ------------------------------------------------------------------ rules

def order_key(seed, repo, sha):
    return hashlib.sha256(f"{seed}:{repo}:{sha}".encode()).hexdigest()


def title_of(message):
    """The subject, or for a "Merge pull request" commit the PR's title."""
    lines = message.strip().split("\n")
    if MERGE_SUBJECT.match(lines[0]):
        for line in lines[1:]:
            if line.strip():
                return line.strip()
    return lines[0].strip()


def pr_of(message):
    """(kind, PR number) of a merge or squash commit, or (None, None)."""
    subject = message.strip().split("\n")[0]
    for kind, rx in (("merge", MERGE_SUBJECT), ("squash", SQUASH_SUBJECT)):
        if m := rx.search(subject):
            return kind, int(m.group(1))
    return None, None


def compile_groups(cfg):
    return {k: [re.compile(p, re.I) for p in v] for k, v in cfg["groups"].items()}


def group_of(message, groups):
    title = title_of(message)
    if any(p.search(title) for p in groups["revert_title"]):
        return "revert"
    if any(p.search(title) for p in groups["repair_title"]):
        return "repair"
    if any(p.search(message) for p in groups["repair_anywhere"]):
        return "repair"
    return None


def clean(text):
    """A quoted subject, without anything that would notify somebody."""
    return text.replace("@", "")


REVERTED_SHA = re.compile(r"\bThis reverts (?:commit|merge) ([0-9a-f]{7,40})\b", re.I)
REVERTED_PR = re.compile(r"\bReverts? (?:[\w.-]+/[\w.-]+)?#(\d+)\b|\bpull/(\d+)\b", re.I)


def revert_target(message, index_of_sha, index_of_pr, at):
    """Index of the first-parent commit a revert undoes, or None. `at` is the
    revert's own index: a target must be older."""
    for m in REVERTED_SHA.finditer(message):
        hits = [i for s, i in index_of_sha.items() if s.startswith(m.group(1))]
        if len(hits) == 1 and hits[0] < at:
            return hits[0]
    title = title_of(message)
    numbers = [int(n) for n in re.findall(r"#(\d+)", title)]
    own = pr_of(message)[1]
    body = [int(a or b) for a, b in REVERTED_PR.findall(message)]
    for n in body + numbers:
        i = index_of_pr.get(n)
        if n != own and i is not None and i < at:
            return i
    return None


# ------------------------------------------------------------------ git

def clone_path(work, repo):
    return os.path.join(work, "repos", slug(repo) + ".git")


def ensure_clone(work, repo, head, url=None):
    """Full history (a shallow clone gives wrong merge-bases), no file contents."""
    path = clone_path(work, repo)
    if not os.path.isdir(path):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        tmp = path + ".tmp"
        subprocess.run(["rm", "-rf", tmp], check=True)
        subprocess.run(["git", "clone", "--quiet", "--bare", "--single-branch", "--no-tags",
                        "--filter=blob:none", url or f"https://github.com/{repo}", tmp], check=True)
        os.replace(tmp, path)
    if not have(path, head):
        fetch(path, head)
    return path


def have(clone, sha):
    """Whether the clone holds the commit."""
    return git(clone, "cat-file", "-e", sha + "^{commit}", check=False).returncode == 0


def fetch(clone, *refs):
    return git(clone, "fetch", "--quiet", "--no-tags", "--no-write-fetch-head", "--filter=blob:none",
               "origin", *refs, check=False).returncode == 0


def walk(clone, head, since, until):
    """The first-parent chain, oldest first: [{sha, parents, time, message, files}]
    from a window before `since` to `until`. `files` are the paths each commit
    changed against its first parent."""
    raw = git(clone, "log", "--first-parent", "-m", "--no-renames", "--name-only", "-z",
              f"--format={START}%H{FIELD}%P{FIELD}%ct{FIELD}%B{FIELD}", head).stdout.decode("utf-8", "replace")
    got = []
    for rec in raw.split(START)[1:]:
        sha, parents, time, message, files = rec.split(FIELD, 4)
        time = int(time)
        if since <= time < until:
            got.append({"sha": sha, "parents": parents.split(), "time": time, "message": message,
                        "files": [f.strip("\n") for f in files.split("\0") if f.strip("\n")]})
    got.reverse()
    return got


def scan_commits(chain, cfg, repo):
    """The candidates among `chain`, in reading order, and what was left out."""
    rules = cfg["rules"]
    since, window = int(rules["since"].timestamp()), rules["window_hours"] * 3600
    groups = compile_groups(cfg)
    index_of_sha = {c["sha"]: i for i, c in enumerate(chain)}
    index_of_pr = {}
    for i, c in enumerate(chain):
        n = pr_of(c["message"])[1]
        if n is not None:
            index_of_pr.setdefault(n, i)
    touched = {}
    for i, c in enumerate(chain):
        for f in set(c["files"]):
            touched.setdefault(f, []).append(i)
    counts = {"first_parent_commits": 0, "matched": {"repair": 0, "revert": 0},
              "dropped": {"old_target": 0, "nothing_in_window": 0}}
    found = {"repair": [], "revert": []}
    for i, c in enumerate(chain):
        if c["time"] < since:
            continue
        counts["first_parent_commits"] += 1
        group = group_of(c["message"], groups)
        if group is None:
            continue
        counts["matched"][group] += 1
        target = revert_target(c["message"], index_of_sha, index_of_pr, i) if group == "revert" else None
        in_window = lambda j: 0 <= c["time"] - chain[j]["time"] <= window
        if target is not None and not in_window(target):
            counts["dropped"]["old_target"] += 1
            continue
        near = set()
        for f in set(c["files"]):
            hits = touched[f]
            for j in reversed(hits[:bisect.bisect_left(hits, i)]):
                # Committer dates may run backwards a little: look one window further.
                if c["time"] - chain[j]["time"] > 2 * window:
                    break
                if in_window(j):
                    near.add(j)
        if target is None and not near:
            counts["dropped"]["nothing_in_window"] += 1
            continue
        kind, pr = pr_of(c["message"])
        found[group].append({
            "sha": c["sha"], "group": group, "pr": pr, "time": c["time"],
            "title": clean(title_of(c["message"])), "files": len(c["files"]),
            "target": chain[target]["sha"] if target is not None else None,
            "same_files": [{"sha": chain[j]["sha"], "pr": pr_of(chain[j]["message"])[1],
                            "hours_before": round((c["time"] - chain[j]["time"]) / 3600, 1),
                            "title": clean(title_of(chain[j]["message"]))}
                           for j in sorted(near, reverse=True)[:MAX_SAME_FILES]],
            "same_files_total": len(near)})
    for g in found.values():
        g.sort(key=lambda x: order_key(rules["seed"], repo, x["sha"]))
    return {**counts, "repair": found["repair"], "revert": found["revert"]}


def commit_files(clone, a, b):
    return agent_prs.changed_files(clone, a, b)


def resolve(clone, merge, fetch_head=True):
    """The base and head a pull request had just before `merge` landed it:
    {base, head, merge_base, pr, kind, same_tree}, or {unresolved: reason}."""
    message = out(clone, "log", "-1", "--format=%B", merge)
    parents = out(clone, "log", "-1", "--format=%P", merge).split()
    kind, pr = pr_of(message)
    got = {"merge": merge, "pr": pr}
    if len(parents) == 2:
        kind, head = "merge", parents[1]
    elif len(parents) == 1 and kind == "squash":
        ref = f"refs/yonk/pull/{pr}"
        if git(clone, "rev-parse", "-q", "--verify", ref, check=False).returncode and fetch_head:
            fetch(clone, f"refs/pull/{pr}/head:{ref}")
        p = git(clone, "rev-parse", "-q", "--verify", ref + "^{commit}", check=False)
        if p.returncode:
            return {**got, "unresolved": "no pull request head"}
        head = p.stdout.decode().strip()
    else:
        return {**got, "unresolved": "not a pull request merge"}
    base = parents[0]
    p = git(clone, "merge-base", base, head, check=False)
    if p.returncode:
        return {**got, "unresolved": "no merge base"}
    fork = p.stdout.decode().strip()
    if fork == head:
        return {**got, "unresolved": "head already in base"}
    if kind == "squash" and agent_prs.is_backport(
            commit_files(clone, base, merge) or 0, commit_files(clone, fork, head) or 0):
        return {**got, "unresolved": "backport"}
    return {**got, "kind": kind, "base": base, "head": head, "merge_base": fork}


def tree_matches(clone, r):
    """Whether git's own merge of the two is the tree that landed (False too
    when git leaves a conflict)."""
    p = git(clone, "merge-tree", "--write-tree", r["base"], r["head"], check=False)
    tree = p.stdout.decode(errors="replace").split("\n")[0].strip()
    return p.returncode == 0 and tree == out(clone, "rev-parse", r["merge"] + "^{tree}")


def in_history(clone, a, b):
    """Whether commit `a` is an ancestor of `b`: then b was tested with a, and
    the two are not a pair."""
    return git(clone, "merge-base", "--is-ancestor", a, b, check=False).returncode == 0


# ------------------------------------------------------------------ yonk check

def missing_blobs(clone, commits):
    p = git(clone, "rev-list", "--objects", "--no-object-names", "--missing=print", "--no-walk", "--stdin",
            data="\n".join(commits).encode(), check=False)
    if p.returncode:
        return None
    return sum(1 for line in p.stdout.split(b"\n") if line.startswith(b"?"))


def run_check(clone, yonk, r, timeout=600):
    """One `yonk check`. yonk skips a file whose blob is missing without a word,
    so nothing may be missing, and a run that failed is an error, never "not
    flagged"."""
    commits = [r["base"], r["head"], r["merge_base"]]
    replay.prefetch(clone, commits)
    gone = missing_blobs(clone, commits)
    if gone != 0:
        return {"status": "error", "error": f"{gone} objects missing"}
    cmd = [yonk, "check", "-C", clone, "--base", r["base"], "--head", r["head"], "--format", "json"]
    try:
        p = subprocess.run(cmd, capture_output=True, timeout=timeout,
                           env={**os.environ, "YONK_STATS": "0"})
    except subprocess.TimeoutExpired:
        return {"status": "error", "error": f"timeout after {timeout} s"}
    if p.returncode not in (0, 2):
        return {"status": "error", "error": f"exit {p.returncode}: {p.stderr.decode(errors='replace').strip()[:300]}"}
    try:
        doc = json.loads(p.stdout)
        findings, conflicts = doc["findings"], doc["conflicts"]
    except (ValueError, KeyError, TypeError):
        return {"status": "error", "error": "bad JSON"}
    return {"status": "ok", "exit": p.returncode, "files": doc["files"],
            "findings": findings, "conflicts": conflicts}


# ------------------------------------------------------------------ commands

def repo_entry(cfg, name):
    for r in cfg["repo"]:
        if r["name"] == name:
            return r
    raise SystemExit(f"{name} is not in repos.toml")


def load_verdicts(path=None):
    path = path or os.path.join(DATA, "verdicts.toml")
    if not os.path.exists(path):
        return []
    with open(path, "rb") as f:
        return tomllib.load(f).get("candidate", [])


def is_pair(v):
    """Whether two changes clashed: a kept break, or one that counts only in
    the wider number (a lint rule, a dependency list, a generated file)."""
    return v["cause"] == "two_changes" or bool(v.get("two_changes"))


def cmd_scan(cfg, a):
    r = repo_entry(cfg, a.only)
    rules = cfg["rules"]
    clone = ensure_clone(a.work, a.only, r["head"])
    since = int(rules["since"].timestamp())
    chain = walk(clone, r["head"], since - 4 * rules["window_hours"] * 3600, int(rules["until"].timestamp()))
    doc = {"config": config_hash(), "repo": a.only, "head": r["head"], **scan_commits(chain, cfg, a.only)}
    write_json(os.path.join(DATA, slug(a.only), "candidates.json"), doc)
    print(f"{a.only}: {doc['first_parent_commits']} commits, matched {doc['matched']}, dropped {doc['dropped']}, "
          f"left {len(doc['repair'])} repairs, {len(doc['revert'])} reverts")


def pick_sample(clone, chain, cfg, repo, kept, fetch_head=True):
    """The first `sample_per_repo` pull request merges in seeded order that
    resolve and where main had moved since the branch left it."""
    rules = cfg["rules"]
    since = int(rules["since"].timestamp())
    pool = [c for c in chain if c["time"] >= since and
            (pr_of(c["message"])[1] is not None or len(c["parents"]) == 2)]
    pool.sort(key=lambda c: order_key(rules["seed"], repo, c["sha"]))
    merges, skipped = [], []
    for c in pool:
        if len(merges) == rules["sample_per_repo"]:
            break
        if c["sha"] in kept:
            skipped.append({"merge": c["sha"], "reason": "kept break"})
            continue
        r = resolve(clone, c["sha"], fetch_head)
        if "unresolved" in r:
            skipped.append({"merge": c["sha"], "reason": r["unresolved"]})
        elif r["merge_base"] == r["base"]:
            skipped.append({"merge": c["sha"], "reason": "main had not moved"})
        else:
            merges.append({**r, "title": clean(title_of(c["message"])), "same_tree": tree_matches(clone, r)})
    return {"pool": len(pool), "merges": merges, "skipped": skipped}


def cmd_sample(cfg, a):
    r = repo_entry(cfg, a.only)
    rules = cfg["rules"]
    clone = ensure_clone(a.work, a.only, r["head"])
    chain = walk(clone, r["head"], int(rules["since"].timestamp()), int(rules["until"].timestamp()))
    kept = {v["second"] for v in load_verdicts() if v["repo"] == a.only and is_pair(v)}
    doc = {"config": config_hash(), "repo": a.only, **pick_sample(clone, chain, cfg, a.only, kept)}
    write_json(os.path.join(DATA, slug(a.only), "sample.json"), doc)
    print(f"{a.only}: {len(doc['merges'])} merges of {doc['pool']}, {len(doc['skipped'])} skipped")


def cmd_resolve(cfg, a):
    clone = ensure_clone(a.work, a.only, repo_entry(cfg, a.only)["head"])
    for sha in a.shas:
        r = resolve(clone, sha)
        if "unresolved" not in r:
            r["same_tree"] = tree_matches(clone, r)
        print(json.dumps(r))


RESULT = ("status", "exit", "files", "findings", "conflicts")


def good_results(path, yonk):
    """The finished runs of a saved checks.json by merge, if it was made with
    these rules and this yonk. An error is not among them: it runs again."""
    if not os.path.exists(path):
        return {}
    doc = read_json(path)
    if (doc["config"], doc["yonk"]) != (config_hash(), yonk):
        return {}
    return {x["merge"]: {k: x[k] for k in RESULT} for x in doc["breaks"] + doc["sample"] if x["status"] == "ok"}


def cmd_check(cfg, a):
    clone = ensure_clone(a.work, a.only, repo_entry(cfg, a.only)["head"])
    path = os.path.join(DATA, slug(a.only), "sample.json")
    merges = read_json(path)["merges"] if os.path.exists(path) else []
    pairs = [(v, resolve(clone, v["second"])) for v in load_verdicts() if v["repo"] == a.only and is_pair(v)]
    # One fetch for the whole repo; run_check still insists that nothing is missing.
    replay.prefetch(clone, sorted({r[k] for r in [r for _, r in pairs] + merges if "base" in r
                                   for k in ("base", "head", "merge_base")}))
    done = good_results(os.path.join(DATA, slug(a.only), "checks.json"), a.yonk_commit) if a.retry else {}

    def check(r):
        return done.get(r["merge"]) or run_check(clone, a.yonk, r)

    breaks = []
    for v, r in pairs:
        if "unresolved" in r:
            res = {"status": "error", "error": r["unresolved"]}
        else:
            r["same_tree"] = tree_matches(clone, r)
            res = check(r)
        breaks.append({"candidate": v["sha"], **r, **res})
    sample = [{"merge": r["merge"], **check(r)} for r in merges]
    write_json(os.path.join(DATA, slug(a.only), "checks.json"),
               {"config": config_hash(), "repo": a.only, "yonk": a.yonk_commit,
                "breaks": breaks, "sample": sample})
    bad = [x for x in breaks + sample if x["status"] == "error"]
    print(f"{a.only}: {len(breaks)} breaks, {len(sample)} sample merges, {len(bad)} errors, "
          f"{sum(len(x.get('findings', [])) for x in sample)} sample findings")


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("scan", "sample", "resolve", "check"):
        p = sub.add_parser(name)
        p.add_argument("--work", required=True)
        p.add_argument("--only", required=True)
        if name == "resolve":
            p.add_argument("shas", nargs="+")
        if name == "check":
            p.add_argument("--yonk", required=True)
            p.add_argument("--yonk-commit", required=True)
            p.add_argument("--retry", action="store_true", help="keep saved results, run only what failed")
    a = ap.parse_args(argv)
    {"scan": cmd_scan, "sample": cmd_sample, "resolve": cmd_resolve, "check": cmd_check}[a.cmd](load_config(), a)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
