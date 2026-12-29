#!/usr/bin/env python3
"""Run the broken pairs of bench/main-breaks through `yonk queue` (bead yonk-1lp83.14).

    python3 -I queue.py run --work WORK --only REPO --yonk PATH --yonk-commit SHA [--retry] [--sample DIR]
        Clone REPO, queue its pairs as two pull requests each, write
        queue-data/<slug>.json after every pair, and delete the clone. --retry
        keeps the saved results of the same yonk and runs only what is missing
        or ended in an error. Run one repo at a time: a check can need 6 GB.
    python3 -I queue.py report [--check] [--sample DIR]
        Rebuild the tables of QUEUE.md from queue-data/, offline. --check exits
        1 if they are not up to date.

--sample picks the directory with the sample's repos.toml, data/, queue-data/ and
QUEUE.md. The default is this directory, the first sample; `second` is the other.
The samples are never added together.

A real pair is queued on the commit just before its first change landed, once in
each order. An ordinary pair is a sample merge and the commit it landed on,
queued on the commit before that. The queue runs with --strict-check and `true`
as its test command: it checks candidates out, but nothing of a repo is built or
run. Only `run` touches the network.
"""

import os
import sys

# This file is called like the standard library's `queue`, which subprocess and
# concurrent.futures import. Run as a script, keep its directory out of the
# search path; imported as `queue` (`unittest discover` puts the directory
# first), hand out the standard module instead.
HERE = os.path.dirname(os.path.abspath(__file__))
_elsewhere = [p for p in sys.path if os.path.abspath(p or ".") != HERE]
if __name__ == "__main__":
    sys.path[:] = _elsewhere
elif __name__ == "queue":
    from importlib.machinery import PathFinder
    from importlib.util import module_from_spec
    _spec = PathFinder.find_spec("queue", _elsewhere)
    sys.modules["queue"] = module_from_spec(_spec)
    _spec.loader.exec_module(sys.modules["queue"])

import argparse
import collections
import importlib.util
import json
import re
import shutil
import signal
import subprocess
import time
import tomllib


def _load(name):
    spec = importlib.util.spec_from_file_location("mbq_" + name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    sys.modules["mbq_" + name] = mod
    spec.loader.exec_module(mod)
    return mod


if __name__ != "queue":  # nobody uses this copy, and its importer may be half loaded
    collect, tables = _load("collect"), _load("report")
    git, out, slug = collect.git, collect.out, collect.slug

DATA = os.path.join(HERE, "queue-data")
QUEUE_MD = os.path.join(HERE, "QUEUE.md")
BRANCH = "yonk-bench-queue"
QUEUE_REF = "refs/yonk/queue"
ORDERS = ([1, 2], [2, 1])
ORDINARY_PER_REPO = 10
WHO = {f"GIT_{who}_{k}": v for who in ("AUTHOR", "COMMITTER")
       for k, v in (("NAME", "yonk-bench"), ("EMAIL", "bench@yonk.invalid"), ("DATE", "1700000000 +0000"))}


def use(root):
    """Read and write the sample in directory `root` from here on."""
    global DATA, QUEUE_MD
    root = os.path.abspath(root)
    config = os.path.join(root, "repos.toml")
    if not os.path.isfile(config):
        sys.exit(f"queue.py: no sample in {root}: repos.toml is missing")
    DATA, QUEUE_MD = os.path.join(root, "queue-data"), os.path.join(root, "QUEUE.md")
    collect.DATA, collect.CONFIG = os.path.join(root, "data"), config
    # Both took the first sample's path as a default argument when they were defined.
    collect.config_hash.__defaults__ = collect.load_config.__defaults__ = (config,)


# ------------------------------------------------------------------ pairs

class PairError(Exception):
    """A pair that can't be queued. It is saved as an error, never as a result."""


def parent(clone, sha):
    return out(clone, "rev-parse", "--verify", sha + "^1^{commit}")


def fetched(clone, *commits):
    """Get the file contents of `commits`; missing ones would be skipped by yonk
    without a word."""
    commits = list(dict.fromkeys(commits))
    collect.replay.prefetch(clone, commits)
    gone = collect.missing_blobs(clone, commits)
    if gone != 0:
        raise PairError(f"{gone} objects missing")


def fetch_history(clone, start, bases):
    """Get, in one go, every file version of main since `bases`. To name the pull
    request a rejected one clashes with, the queue checks older commits of main;
    git would fetch those files one by one, for many minutes."""
    p = git(clone, "rev-list", "--objects", "--no-object-names", "--missing=print", "--stdin",
            data="\n".join([start, *(f"^{b}" for b in bases)]).encode(), check=False)
    want = [line[1:] for line in p.stdout.split(b"\n") if line.startswith(b"?")]
    for i in range(0, len(want), 100_000):
        git(clone, "-c", "fetch.negotiationAlgorithm=noop", "fetch", "--quiet", "origin", "--no-tags",
            "--no-write-fetch-head", "--recurse-submodules=no", "--filter=blob:none", "--stdin",
            data=b"\n".join(want[i:i + 100_000]) + b"\n", check=False)


def merge_bases(clone, a, b):
    return git(clone, "merge-base", "--all", a, b, check=False).stdout.decode().split()


def replay_onto(clone, commit, onto):
    """`commit`, a change without a pull request, as one commit on `onto`."""
    before = parent(clone, commit)
    fetched(clone, before, commit, onto)
    p = git(clone, "merge-tree", "--write-tree", f"--merge-base={before}", onto, commit, check=False)
    if p.returncode:
        raise PairError("the second change does not replay cleanly")
    tree = p.stdout.decode().split("\n")[0]
    return out(clone, "commit-tree", tree, "-p", onto, "-m", f"Replay of {commit}", env=WHO)


def apart(clone, *pairs):
    for a, b in pairs:
        if collect.in_history(clone, a, b):
            raise PairError(f"{b[:12]} already contains {a[:12]}")


def real_pair(clone, first, second, fetch_head=True):
    """The two changes as pull requests on the last main without either."""
    start = parent(clone, first)
    one = collect.resolve(clone, first, fetch_head)
    if "unresolved" not in one and collect.tree_matches(clone, one):
        h1, k1 = one["head"], "pr"
    else:
        h1, k1 = first, "landed"
    two = collect.resolve(clone, second, fetch_head)
    if "unresolved" not in two:
        h2, k2 = two["head"], "pr"
    else:
        h2, k2 = replay_onto(clone, second, start), "replayed"
    apart(clone, (h1, h2), (h2, h1), (first, h2))
    return {"start": start, "heads": [h1, h2], "head_kind": [k1, k2]}, None if k2 == "replayed" else two


def ordinary_pair(clone, m):
    """A sample merge and the commit it landed on."""
    if not collect.have(clone, m["head"]):
        collect.fetch(clone, m["head"])
    if not collect.have(clone, m["head"]):
        raise PairError("no pull request head")
    apart(clone, (m["base"], m["head"]), (m["head"], m["base"]))
    return {"start": parent(clone, m["base"]), "heads": [m["base"], m["head"]], "head_kind": ["landed", "pr"]}


# ------------------------------------------------------------------ the queue

def git_merge(clone, start, heads):
    """What git alone makes of merging `heads` onto `start`, one after the other."""
    cur = start
    for h in heads:
        p = git(clone, "merge-tree", "--write-tree", "--name-only", "--no-messages", cur, h, check=False)
        lines = p.stdout.decode(errors="replace").split("\n")
        if p.returncode == 1:
            return {"clean": False, "conflicts": sorted({x for x in lines[1:] if x})}
        if p.returncode:
            raise PairError("git merge-tree failed")
        cur = out(clone, "commit-tree", lines[0], "-p", cur, "-p", h, "-m", "git merge", env=WHO)
    return {"clean": True, "tree": out(clone, "rev-parse", cur + "^{tree}")}


def call(cmd, timeout):
    """(exit code or None after a timeout, stdout, stderr). A timeout kills the
    whole process group: yonk's git children would go on otherwise."""
    env = {**os.environ, "YONK_STATS": "0", "GIT_LFS_SKIP_SMUDGE": "1", "GIT_TERMINAL_PROMPT": "0"}
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL,
                         env=env, start_new_session=True)
    try:
        o, e = p.communicate(timeout=timeout)
        code = p.returncode
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        o, e = p.communicate()
        code = None
    return code, o.decode(errors="replace"), e.decode(errors="replace")


def check_at(clone, yonk, base, head, timeout):
    bases = merge_bases(clone, base, head)
    if not bases:
        return {"status": "error", "error": "no merge base"}
    return {"base": base, **collect.run_check(clone, yonk, {"base": base, "head": head, "merge_base": bases[0]}, timeout)}


def run_queue(clone, yonk, start, heads, order, timeout=3600):
    """Queue `heads` as PRs 1, 2, ... in `order` on `start`, and run the queue
    until it is empty."""
    began = time.monotonic()
    bases = [b for a in (start, *heads) for h in heads if a != h for b in merge_bases(clone, a, h)]
    try:
        fetched(clone, start, *heads, *bases)
        for h in heads:
            fetch_history(clone, start, merge_bases(clone, start, h))
        merged = git_merge(clone, start, [heads[n - 1] for n in order])
    except PairError as e:
        return {"order": order, "error": str(e)}
    git(clone, "update-ref", "-d", QUEUE_REF)
    git(clone, "update-ref", f"refs/heads/{BRANCH}", start)
    q = [yonk, "queue", "-C", clone, "--main", BRANCH]
    got = {"order": order, "exits": [], "git": merged}
    steps = [[*q, "enqueue", "--pr", str(n), "--head", heads[n - 1]] for n in order]
    steps.append([*q, "run", "--strict-check", "--test-cmd", "true"])
    steps.append([*q, "status", "--json"])
    for cmd in steps:
        code, o, e = call(cmd, timeout)
        got["exits"].append(code)
        if code != 0:
            what = f"timeout after {timeout} s" if code is None else f"exit {code}: {e.strip()[:300]}"
            return {**got, "error": f"{cmd[5]}: {what}"}
        if "run" in cmd:
            got["output"] = o.splitlines()
    try:
        doc = json.loads(o)
        got["log"], got["left"] = doc["log"], [x["pr"] for x in doc["entries"]]
    except (ValueError, KeyError, TypeError):
        return {**got, "error": "status: bad JSON"}
    got["final"] = out(clone, "rev-parse", f"refs/heads/{BRANCH}")
    got["final_tree"] = out(clone, "rev-parse", got["final"] + "^{tree}")
    # The queue's reason has no kind of finding: ask the check again, on main as
    # it was then, and on the main both started from.
    at, got["checks"] = start, []
    for ev in got["log"]:
        if ev["event"] == "landed":
            at = ev["commit"]
        elif ev["event"] == "ejected":
            c = {"pr": ev["pr"], "then": check_at(clone, yonk, at, heads[ev["pr"] - 1], timeout)}
            if at != start:
                c["start"] = check_at(clone, yonk, start, heads[ev["pr"] - 1], timeout)
            got["checks"].append(c)
    got["seconds"] = round(time.monotonic() - began)
    return got


def classify(run, prs=(1, 2)):
    """What the queue did: {"result": "landed"}, {"result": "ejected",
    "ejections": [{pr, by, alone, reason}]} or {"result": "error", "why"}.
    `alone`: nothing had landed yet, so it says nothing about the pair."""
    def error(why):
        return {"result": "error", "why": why}
    if run.get("error"):
        return error(run["error"])
    if any(run.get("exits", [None])):
        return error("non-zero exit")
    if any(c is None for c in run.get("exits", [None])):
        return error("timeout")
    if not isinstance(run.get("log"), list) or run.get("left") is None:
        return error("no queue log")
    if run["left"]:
        return error(f"still queued: {run['left']}")
    landed, ejections = [], []
    for ev in run["log"]:
        if ev["event"] == "landed":
            landed += ev["prs"]
            continue
        reason = ev["reason"]
        if reason.startswith("yonk check:"):
            by = "check"
        elif "conflicts with main" in reason:
            by = "conflict"
        else:  # tests failed, already on main, head not found, no common history
            return error(f"#{ev['pr']}: {reason}")
        ejections.append({"pr": ev["pr"], "by": by, "alone": not landed, "reason": reason})
    if sorted(landed + [e["pr"] for e in ejections]) != sorted(prs):
        return error("a PR is missing from the log")
    return {"result": "ejected", "ejections": ejections} if ejections else {"result": "landed"}


# ------------------------------------------------------------------ run

def bad(entry):
    return bool(entry.get("error")) or any(classify(r)["result"] == "error" for r in entry["runs"]) or \
        any(c[k]["status"] != "ok" for r in entry["runs"] for c in r.get("checks", []) for k in ("then", "start") if k in c) or \
        (entry.get("check_now") or {"status": "ok"})["status"] != "ok"


def queued(clone, yonk, make, orders, timeout):
    """One saved pair. Whatever goes wrong with it is its error; the others go on."""
    try:
        pair, second = make()
        entry = {**pair, "runs": [run_queue(clone, yonk, pair["start"], pair["heads"], o, timeout) for o in orders]}
        if second:  # what `yonk check` alone says today, on the base the second one had
            entry["check_now"] = {"base": second["base"], **collect.run_check(clone, yonk, second, timeout)}
        return entry
    except (PairError, RuntimeError) as e:
        return {"error": str(e)[:300], "runs": []}


def saved(path, yonk_commit):
    """The good results of an earlier run with these rules and this yonk."""
    if not os.path.exists(path):
        return {}
    doc = collect.read_json(path)
    if (doc["config"], doc["yonk"]) != (collect.config_hash(), yonk_commit):
        return {}
    return {(k, x["id"]): x for k in ("real", "ordinary") for x in doc[k] if not bad(x)}


def run_repo(cfg, a, url=None):
    entry = collect.repo_entry(cfg, a.only)
    path = os.path.join(DATA, slug(a.only) + ".json")
    done = saved(path, a.yonk_commit) if a.retry else {}
    doc = {"config": collect.config_hash(), "repo": a.only, "yonk": a.yonk_commit, "real": [], "ordinary": []}
    work = [("real", v["sha"], v) for v in collect.load_verdicts()
            if v["repo"] == a.only and v["cause"] == "two_changes"]
    sample = collect.read_json(os.path.join(collect.DATA, slug(a.only), "sample.json"))["merges"]
    work += [("ordinary", m["merge"], m) for m in sample[:ORDINARY_PER_REPO]]
    yonk = os.path.abspath(a.yonk)
    try:
        clone = None
        if any((kind, key) not in done for kind, key, _ in work):
            clone = collect.ensure_clone(a.work, a.only, entry["head"], url)
        for kind, key, x in work:
            if (kind, key) in done:
                got = done[kind, key]
            elif kind == "real":
                got = queued(clone, yonk, lambda: real_pair(clone, x["first"], x["second"]), ORDERS, a.timeout)
            else:
                got = queued(clone, yonk, lambda: (ordinary_pair(clone, x), None), ORDERS[:1], a.timeout)
            doc[kind].append({**got, "id": key})
            collect.write_json(path, doc)
            print(f"{a.only} {kind} {key[:12]}: "
                  f"{got.get('error') or [describe(classify(r)) for r in got['runs']]}", flush=True)
    finally:
        shutil.rmtree(collect.clone_path(a.work, a.only), ignore_errors=True)
        shutil.rmtree(collect.clone_path(a.work, a.only) + ".tmp", ignore_errors=True)
    return doc


def describe(c):
    if c["result"] == "error":
        return f"error: {c['why']}"
    if c["result"] == "landed":
        return "landed"
    return "; ".join(f"#{e['pr']} ejected by {e['by']}{' alone' if e['alone'] else ''}" for e in c["ejections"])


# ------------------------------------------------------------------ report

RESULTS = ("check", "conflict", "other", "landed", "error")


def order_name(order):
    return "-".join(map(str, order))


def load():
    """The saved runs per repo, in the order of repos.toml, and what was judged."""
    cfg = collect.load_config()
    paths = {r["name"]: os.path.join(DATA, slug(r["name"]) + ".json") for r in cfg["repo"]}
    judged = tables.read_toml(os.path.join(DATA, "judgements.toml"))
    return {"repos": {n: collect.read_json(p) for n, p in paths.items()},
            "verdicts": {v["sha"]: v for v in collect.load_verdicts()},
            "sample": {m["merge"]: m for n in paths for m in
                       collect.read_json(os.path.join(collect.DATA, slug(n), "sample.json"))["merges"]},
            "real": {(j["candidate"], j["order"], j["pr"]): j for j in judged.get("real", [])},
            "ordinary": {(j["merge"], j["pr"]): j for j in judged.get("ordinary", [])},
            "surprises": judged.get("surprise", [])}


def result_of(entry, i):
    """What the queue did with run `i` of a saved pair."""
    if entry.get("error"):
        return {"result": "error", "why": entry["error"]}
    return classify(entry["runs"][i])


def real_result(d, entry, i):
    """One of RESULTS. An ejection counts for the pair only if it was judged to
    name the break and something had landed before it."""
    got = result_of(entry, i)
    if got["result"] != "ejected":
        return got["result"]
    for e in got["ejections"]:
        if not e["alone"] and d["real"][entry["id"], order_name(ORDERS[i]), e["pr"]]["names_break"]:
            return e["by"]
    return "other"


def kinds(run, pr):
    """The findings of the check that ejected `pr`, counted by kind."""
    for c in run["checks"]:
        if c["pr"] == pr:
            return collections.Counter(f["kind"] for f in c["then"].get("findings", []))
    return collections.Counter()


def without_pair(run, e):
    """Whether the PR is ejected without the other one: before anything landed,
    or for something the check also says about it on the main both started from."""
    start = next((c["start"] for c in run["checks"] if c["pr"] == e["pr"] and "start" in c), {})
    return e["alone"] or bool(start.get("findings") or start.get("conflicts"))


def cell(text, limit=260):
    text = re.sub(r"\s+", " ", text).replace("@", "").replace("|", "\\|")
    return text if len(text) <= limit else text[:limit].rstrip("\\ `") + "..."


def finding(run, e):
    if e["by"] == "conflict":
        return "conflict in " + ", ".join(f"`{cell(f)}`" for f in e["reason"].split(": ", 1)[1].split(", "))
    named = ", ".join(f"`{k}`" + (f" x{n}" if n > 1 else "") for k, n in sorted(kinds(run, e["pr"]).items()))
    return f"{named}; first: {cell(re.sub(r'^yonk check: .*?first: ', '', e['reason'], flags=re.S))}"


def rows_real(d):
    return [(repo, e) for repo, doc in d["repos"].items() for e in doc["real"]]


def totals_table(d):
    pairs = [e for _, e in rows_real(d)]
    per = [[real_result(d, e, i) for e in pairs] for i in range(len(ORDERS))]
    rows = []
    for name, got in zip(("As they landed (first, second)", "The other way round (second, first)"), per):
        n = collections.Counter(got)
        rows.append([name, len(got), tables.share(n["check"] + n["conflict"], len(got)), *(n[k] for k in RESULTS)])
    caught = [sum(r in ("check", "conflict") for r in two) for two in zip(*per)]
    return tables.table(["Order", "Pairs", "Kept off main for the real break", "By the check", "By a conflict",
                         "Kept off for something else", "Both landed", "Error"], rows) + [
        "", f"Kept off for the real break in both orders: {caught.count(2)}. In one order only: {caught.count(1)}.",
        "", check_alone(d)]


def check_alone(d):
    """What `yonk check` of the same version says without a queue, on the base
    the second change really had."""
    n = collections.Counter()
    for _, e in rows_real(d):
        now, file = e.get("check_now"), d["verdicts"][e["id"]]["file"]
        if not now or now["status"] != "ok":
            n["not run"] += 1
        elif any(f["kind"] != "both-edited" for f in now["findings"]):
            n["finding"] += 1
        elif file in now["conflicts"]:
            n["conflict"] += 1
        else:
            n["nothing"] += 1
    return (f"The same yonk without a queue, `yonk check` on the base the second change really had: a finding other than "
            f"`both-edited` in {n['finding']} pairs, the breaking file in conflict in {n['conflict']}, neither in "
            f"{n['nothing']}, not run in {n['not run']}.")


WORDS = {"check": "**kept off, by the check**", "conflict": "**kept off, by a conflict**",
         "other": "kept off, for something else", "landed": "landed", "error": "error"}


def pairs_table(d):
    rows = []
    for repo, e in rows_real(d):
        v = d["verdicts"][e["id"]]
        row = [repo.split("/")[1], tables.link(repo, v["first"]), tables.link(repo, v["second"]), cell(f"`{v['symbol']}`")]
        notes = []
        for i, order in enumerate(ORDERS):
            got = result_of(e, i)
            row.append(WORDS[real_result(d, e, i)])
            if got["result"] == "error":
                notes.append(f"{order_name(order)}: {cell(got['why'])}")
            for x in got.get("ejections", []):
                j = d["real"][e["id"], order_name(order), x["pr"]]
                notes.append(f"{order_name(order)}: PR {x['pr']} out{', also without the other one' if without_pair(e['runs'][i], x) else ''}: "
                             f"{finding(e['runs'][i], x)}. Names the break: {'yes' if j['names_break'] else 'no'}. {cell(j['why'])}")
        rows.append([*row, "<br>".join(notes)])
    return tables.table(["Repo", "First (PR 1)", "Second (PR 2)", "What broke", "Order 1-2", "Order 2-1", "Finding"], rows, 7)


def ordinary_ejections(d):
    return [(repo, e, x) for repo, doc in d["repos"].items() for e in doc["ordinary"]
            for x in result_of(e, 0).get("ejections", [])]


def soft(run, e):
    """Ejected by nothing but `both-edited`, which `yonk check` alone lets pass."""
    return e["by"] == "check" and set(kinds(run, e["pr"])) == {"both-edited"}


def ordinary_table(d):
    keys = ("pairs", "prs", "error", "check", "conflict", "alone", "soft", "hard", "unclear")
    rows, total = [], collections.Counter()
    for repo, doc in d["repos"].items():
        row = collections.Counter(pairs=len(doc["ordinary"]), prs=2 * len(doc["ordinary"]),
                                  error=sum(result_of(e, 0)["result"] == "error" for e in doc["ordinary"]))
        for r, e, x in ordinary_ejections(d):
            if r == repo:
                verdict = d["ordinary"][e["id"], x["pr"]]["verdict"]
                row[x["by"]] += 1
                row["alone"] += without_pair(e["runs"][0], x)
                row["unclear"] += verdict == "unclear"
                if verdict == "wrong":
                    row["soft" if soft(e["runs"][0], x) else "hard"] += 1
        total.update(row)
        rows.append([repo, *(row[k] for k in keys)])
    rows.append(["**All**", *(total[k] for k in keys)])
    wrong = total["soft"] + total["hard"]
    return tables.table(["Repo", "Pairs", "PRs queued", "Pairs in error", "Ejected by the check", "Ejected by a conflict",
                         "Of all ejected: also without the other PR", "Wrong, only `both-edited`", "Wrong, other", "Unclear"], rows) + [
        "", f"Wrong ejections: **{wrong} of {total['prs']} PRs**, in {tables.share(wrong_pairs(d), total['pairs'])} of the pairs."]


def wrong_pairs(d):
    return len({e["id"] for _, e, x in ordinary_ejections(d) if d["ordinary"][e["id"], x["pr"]]["verdict"] == "wrong"})


def ejections_table(d):
    rows = []
    for repo, e, x in ordinary_ejections(d):
        j = d["ordinary"][e["id"], x["pr"]]
        rows.append([repo.split("/")[1], tables.link(repo, e["heads"][0]), tables.link(repo, e["id"]), x["pr"],
                     finding(e["runs"][0], x), j["verdict"], cell(j["why"])])
    return tables.table(["Repo", "PR 1", "PR 2, as merged", "Ejected", "Finding", "Verdict", "Why"], rows, 7)


def surprises_table(d):
    return tables.table(["Surprise", "Seen in", "Filed as"],
                        [[cell(s["what"], 600), cell(s["where"], 400), s.get("bead") or f"to file: {cell(s['follow_up'])}"]
                         for s in d["surprises"]], 3)


def render(d):
    parts = [("Real pairs: totals", totals_table), ("Ordinary pairs: totals", ordinary_table),
             ("Every real pair", pairs_table), ("Every ejection of an ordinary pull request", ejections_table),
             ("Surprises", surprises_table)]
    return "\n".join(line for title, f in parts for line in (f"## {title}", "", *f(d), "")).rstrip("\n")


def report(check):
    with open(QUEUE_MD, encoding="utf-8") as f:
        old = f.read()
    new = tables.splice(old, render(load()))
    if check:
        if new != old:
            root = os.path.dirname(QUEUE_MD)
            name, option = ("bench/main-breaks/QUEUE.md", "") if root == HERE else (QUEUE_MD, f" --sample {root}")
            print(f"{name} is not up to date: run queue.py report{option}", file=sys.stderr)
        return int(new != old)
    with open(QUEUE_MD, "w", encoding="utf-8") as f:
        f.write(new)
    return 0


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("run")
    for name in ("--work", "--only", "--yonk", "--yonk-commit"):
        p.add_argument(name, required=True)
    p.add_argument("--retry", action="store_true", help="keep good saved results, run only the rest")
    p.add_argument("--timeout", type=int, default=3600, help="seconds per yonk command")
    p = sub.add_parser("report")
    p.add_argument("--check", action="store_true")
    for p in sub.choices.values():
        p.add_argument("--sample", default=HERE, metavar="DIR", help="the sample's directory (default: the first sample)")
    a = ap.parse_args(argv)
    use(a.sample)
    if a.cmd == "report":
        return report(a.check)
    run_repo(collect.load_config(), a)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
