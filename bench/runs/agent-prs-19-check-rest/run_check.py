#!/usr/bin/env python3
"""Run `yonk check` on the 64 merges the 19-repo run left out (bead
yonk-dx4j1.1): Yonk solves a file in them, and replay.json's `yonk_check.ran`
does not have them.

    python3 -I bench/runs/agent-prs-19-check-rest/run_check.py --yonk PATH --work WORK
        [--only REPO] [--limit 300] [--jobs 2]

Clones each repo into WORK (agent_pairs_replay.prepare), then runs `yonk check
--base <ours> --head <theirs> --json`: the pairs' own merge commits have an
empty tree, so they can't be checked themselves. A check that is stopped at the
limit while others ran beside it is run again alone, so `time limit` never comes
from a busy machine. results.json is saved after every merge; a second start
does only what is not `checked` or `time limit`, and keeps the verdicts written
into it by hand.
"""

import argparse
import collections
import concurrent.futures
import hashlib
import json
import os
import signal
import subprocess
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
RUNS = os.path.dirname(HERE)
ROOT = os.path.dirname(os.path.dirname(RUNS))
sys.path.insert(0, RUNS)
import agent_pairs_replay as pairs  # noqa: E402

REPLAY = os.path.join(RUNS, "20261225T164533Z-agent-prs-19-repos", "replay.json")
RESULTS = os.path.join(HERE, "results.json")
BUILD = "cargo build --release --locked -p yonk"
COUNT = 64
# Small first; litellm has the slowest merge.
ORDER = ("microsoft/typescript-go", "temporalio/temporal", "mlflow/mlflow", "supabase/supabase",
         "microsoft/vscode", "home-assistant/core", "grafana/grafana", "getsentry/sentry",
         "vercel/next.js", "BerriAI/litellm")
CHECKED, LIMIT, ERROR, MISSING = "checked", "time limit", "error", "missing commits"
STATUSES = (CHECKED, LIMIT, ERROR, MISSING)


def base_name(repo):
    return repo.removesuffix(pairs.SUFFIX)


def solved_and_unchecked():
    """{merge: the files Yonk solves in it}, for the merges left out."""
    with open(REPLAY, encoding="utf-8") as f:
        replay = json.load(f)
    ran = set(replay["yonk_check"]["ran"])
    solved = collections.defaultdict(list)
    for f in replay["files"]:
        if "yonk" not in f["left"] and f["merge"] not in ran:
            solved[f["merge"]].append(f["path"])
    return {m: sorted(p) for m, p in solved.items()}


def selected():
    """Corpus entries of the merges to check, each with its solved files."""
    solved = solved_and_unchecked()
    with tempfile.TemporaryDirectory() as t:
        whole = pairs.write_corpus(pairs.CORPUS, os.path.join(t, "corpus.toml"))
    entries = [{**m, "solved_files": solved[m["merge"]]} for m in whole if m["merge"] in solved]
    if len(entries) != COUNT or len(solved) != COUNT:
        raise SystemExit(f"{len(entries)} of {len(solved)} merges are in the corpus, not {COUNT}")
    return sorted(entries, key=lambda m: ORDER.index(base_name(m["repo"])))


def run_yonk(yonk, clone, parents, limit):
    """One check as {status, seconds, ...}; its git children die with it."""
    start = time.monotonic()
    p = subprocess.Popen([yonk, "check", "--base", parents[0], "--head", parents[1], "-C", clone, "--json"],
                         stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                         start_new_session=True, env={**os.environ, "GIT_TERMINAL_PROMPT": "0"})
    try:
        stdout, stderr = p.communicate(timeout=limit)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        p.communicate()
        return {"status": LIMIT, "seconds": round(time.monotonic() - start, 1)}
    r = {"seconds": round(time.monotonic() - start, 1)}
    text = stderr.decode(errors="replace").strip()[-2000:]
    if p.returncode in (0, 2):  # 2: it found a break
        try:
            doc = json.loads(stdout)
            return {"status": CHECKED, **r, "files": doc["files"], "conflicts": doc["conflicts"],
                    "findings": doc["findings"]}
        except (ValueError, KeyError, TypeError) as e:
            text = f"bad JSON: {e!r}; {text}"
    text = text or stdout.decode(errors="replace").strip()[-2000:]
    return {"status": ERROR, **r, "error": f"exit {p.returncode}: {text}"}


def record(entry, outcome, prepared):
    """The saved form of one merge."""
    r = {k: entry[k] for k in ("repo", "merge", "parents", "base", "solved_files")}
    for d in prepared.get("base_differs", []):
        if d["prs"] == (entry.get("prs") or [entry["pr"]]):
            r["base_found"] = d["found"]
    r.update(outcome)
    if r["status"] == CHECKED:
        # A file in conflict is not checked.
        r["now_conflicted"] = sorted(set(r["solved_files"]) & set(r["conflicts"]))
    return r


def save(doc, path=RESULTS):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(doc, f, indent=1, ensure_ascii=False)
        f.write("\n")
    os.replace(tmp, path)


def build_of(yonk):
    def run(*cmd):
        return subprocess.run(cmd, capture_output=True, text=True, check=True).stdout.strip()

    with open(yonk, "rb") as f:
        sha = hashlib.sha256(f.read()).hexdigest()
    # The last commit that changed the source: a commit of this run doesn't.
    commit = run("git", "-C", ROOT, "log", "-1", "--format=%H", "--", "crates", "Cargo.toml", "Cargo.lock")
    return {"yonk_commit": commit, "yonk_version": run(yonk, "--version"), "yonk_sha256": sha, "build": BUILD}


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--yonk", required=True)
    ap.add_argument("--work", required=True)
    ap.add_argument("--only", help="owner/name")
    ap.add_argument("--limit", type=int, default=300, help="seconds per merge")
    ap.add_argument("--jobs", type=int, default=2)
    a = ap.parse_args(argv)
    yonk, work = os.path.abspath(a.yonk), os.path.abspath(a.work)
    entries = selected()
    head = {**build_of(yonk), "limit_seconds": a.limit}
    done = {}
    if os.path.exists(RESULTS):
        with open(RESULTS, encoding="utf-8") as f:
            old = json.load(f)
        if {k: old.get(k) for k in head} != head:
            raise SystemExit(f"{RESULTS} is from another build or limit; move it away first")
        done = {m["merge"]: m for m in old["merges"]}
    todo = [e for e in entries if done.get(e["merge"], {}).get("status") not in (CHECKED, LIMIT)
            and a.only in (None, base_name(e["repo"]))]
    lock = threading.Lock()

    def keep(entry, outcome, prepared):
        r = record(entry, outcome, prepared)
        with lock:
            done[entry["merge"]] = r
            save({**head, "merges": [done[e["merge"]] for e in entries if e["merge"] in done]})
        print(f"{r['repo']} {r['merge'][:12]} {r['status']} {r.get('seconds', '-')} s "
              f"{len(r.get('findings', []))} findings", flush=True)

    def prepare(repo):
        of_repo = [e for e in todo if e["repo"] == repo]
        try:
            p = pairs.prepare(of_repo, work)
            clone = os.path.join(work, "repos", pairs.slug(repo))
            # The merge-base git finds is the one checked: have its contents too.
            pairs.prefetch(clone, [d["found"] for d in p["base_differs"] if d["found"]])
            return p
        except (OSError, RuntimeError, subprocess.SubprocessError) as e:
            return {"failed": str(e)[-2000:]}

    again = []

    def check(entry, prepared, alone=False):
        if "failed" in prepared:
            return keep(entry, {"status": ERROR, "error": prepared["failed"]}, prepared)
        gone = [c for m in prepared["missing"] for c in m["commits"] if c in entry["parents"]]
        if gone:
            return keep(entry, {"status": MISSING, "missing": gone}, prepared)
        r = run_yonk(yonk, os.path.join(work, "repos", pairs.slug(entry["repo"])), entry["parents"], a.limit)
        if r["status"] == LIMIT and a.jobs > 1 and not alone:
            again.append((entry, prepared))
            return None
        return keep(entry, r, prepared)

    repos = list(dict.fromkeys(e["repo"] for e in todo))
    with concurrent.futures.ThreadPoolExecutor(1) as cloner, concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        ready = {r: cloner.submit(prepare, r) for r in repos}
        checks = []
        for r in repos:
            prepared = ready[r].result()
            checks += [pool.submit(check, e, prepared) for e in todo if e["repo"] == r]
        for c in checks:
            c.result()
    for entry, prepared in again:
        check(entry, prepared, alone=True)
    count = collections.Counter(m["status"] for m in done.values())
    print(f"{len(done)} of {len(entries)} merges: {dict(count)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
