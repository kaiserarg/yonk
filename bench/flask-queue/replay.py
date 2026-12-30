#!/usr/bin/env python3
"""Replay the 20 Flask pull requests of Merget's queue benchmark through `yonk queue`.

    python3 replay.py [WORKDIR] [--yonk PATH] [--runs 3] [--batches 1,4,8]

Needs git 2.38+, Python 3.12 and network access to GitHub and PyPI for the
setup; the queue itself runs on a local bare repository. WORKDIR must be new or
empty (default: a temporary directory). Results go to `results/` next to this
file (--out). Exits 1 if a final main fails its tests or a landed pull request's
head is not in it.
"""

import argparse
import collections
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = "https://github.com/MergetAI/flask-queue-demo-v2.git"
REF = "queue-comparison-cold-r3"
WORKLOAD = "demo/benchmarks/cold-r3/workload.json"
# The steps of the test job in .github/workflows/flask-tests.yml.
TEST_STEPS = [
    "python -m pip install -q -r benchmark/requirements.txt",
    "python -m pip install -q --no-deps --no-build-isolation -e .",
    "python -m pytest -q",
]


def run_tests(log: str) -> int:
    """The queue's test command: run the job's steps here and record the run."""
    start = time.time()
    code, out = 0, ""
    for step in TEST_STEPS:
        done = subprocess.run(step, shell=True, capture_output=True, text=True)
        out += done.stdout + done.stderr
        code = done.returncode
        if code:
            break
    sys.stdout.write(out)
    summary = re.findall(r"^.*(?:passed|failed|error).* in [\d.]+s.*$", out, re.M)
    record = {
        "prs": [int(n) for n in re.findall(r"\d+", os.environ.get("YONK_QUEUE_PRS", ""))],
        "base": os.environ.get("YONK_QUEUE_BASE"),
        "candidate": os.environ.get("YONK_QUEUE_CANDIDATE"),
        "seconds": round(time.time() - start, 3),
        "exit": code,
        "summary": summary[-1].strip("= ") if summary else None,
    }
    with open(log, "a", encoding="utf-8") as f:
        f.write(json.dumps(record) + "\n")
    return code


def sh(*args, **kwargs) -> str:
    return subprocess.run(args, check=True, capture_output=True, text=True, **kwargs).stdout


def git(repo, *args) -> str:
    return sh("git", "-C", str(repo), *args)


def diff_lines(repo, a, b):
    """The lines a diff adds and removes, counted per (file, sign, line)."""
    lines = collections.Counter()
    old = new = None
    in_hunk = False
    for line in git(repo, "diff", "--no-renames", "--no-ext-diff", "-U0", a, b).split("\n"):
        if line.startswith("diff --git"):
            in_hunk = False
        elif not in_hunk and line.startswith("--- "):
            old = line[6:]
        elif not in_hunk and line.startswith("+++ "):
            new = line[6:]
        elif line.startswith("@@"):
            in_hunk = True
        elif in_hunk and line[:1] in ("+", "-"):
            lines[(new if line[0] == "+" else old, line[0], line[1:])] += 1
    return lines


def check_changes(repo, heads, final):
    """For each landed pull request: is its change in the final main?"""
    merges = {}
    for row in git(repo, "log", "--reverse", "--first-parent", "--format=%H %s", final).splitlines():
        commit, subject = row.split(" ", 1)
        found = re.match(r"Merge PR #(\d+) \(yonk queue\)", subject)
        if found:
            merges[int(found[1])] = commit
    order = list(merges)
    applied = {n: diff_lines(repo, f"{m}^1", m) for n, m in merges.items()}
    checks = {}
    for n, merge in merges.items():
        head = heads[n]
        base = git(repo, "merge-base", f"{merge}^1", head).strip()
        own = diff_lines(repo, base, head)
        ancestor = subprocess.run(
            ["git", "-C", str(repo), "merge-base", "--is-ancestor", head, final]
        ).returncode == 0
        # Added lines that are no longer in the final file, and who removed them.
        gone = []
        files = collections.defaultdict(collections.Counter)
        for (path, sign, line), count in own.items():
            if sign == "+" and line.strip():
                files[path][line] += count
        for path, added in sorted(files.items()):
            shown = subprocess.run(
                ["git", "-C", str(repo), "show", f"{final}:{path}"], capture_output=True, text=True
            )
            missing = added - collections.Counter(shown.stdout.split("\n"))
            for line, count in missing.items():
                later = [m for m in order[order.index(n) + 1 :] if applied[m][(path, "-", line)]]
                gone.append({"file": path, "line": line, "count": count, "removed_by": later})
        checks[n] = {
            "merge_commit": merge,
            "head_is_ancestor_of_final_main": ancestor,
            "merge_applied_same_lines_as_pr": applied[n] == own,
            "only_in_pr": sorted([list(k) for k in (own - applied[n])]),
            "only_in_merge": sorted([list(k) for k in (applied[n] - own)]),
            "added_lines": sum(sum(c.values()) for c in files.values()),
            "added_lines_not_in_final_main": gone,
        }
    return checks


def one_run(args, work: Path, pulls, base: str, batch: int, number: int):
    name = f"batch{batch}-run{number}"
    home = work / name
    home.mkdir()
    bare = home / "origin.git"
    sh("git", "init", "-q", "--bare", "-b", "main", str(bare))
    git(bare, "fetch", "-q", str(work / "mirror.git"), f"{base}:refs/heads/main",
        *[f"{p['originalHead']}:refs/pull/{p['exhibitPR']}/head" for p in pulls])
    tests = home / "tests.jsonl"
    tests.touch()
    load = os.getloadavg()[0]

    start = time.time()
    for p in pulls:
        sh(args.yonk, "queue", "-C", str(bare), "enqueue",
           "--pr", str(p["exhibitPR"]), "--head", p["originalHead"])
    command = f"python {Path(__file__).resolve()} --run-test {tests}"
    proc = subprocess.Popen(
        [args.yonk, "queue", "-C", str(bare), "run", "--max-batch", str(batch), "--test-cmd", command],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    output, last_landing = [], None
    for line in proc.stdout:
        at = time.time() - start
        output.append(f"{at:8.2f} {line}")
        if line.startswith("landed "):
            last_landing = at
    code = proc.wait()
    if code != 0:
        sys.exit(f"{name}: yonk queue run exited {code}:\n{''.join(output[-40:])}")

    status = json.loads(sh(args.yonk, "queue", "-C", str(bare), "status", "--json"))
    final = git(bare, "rev-parse", "main").strip()
    heads = {p["exhibitPR"]: p["originalHead"] for p in pulls}

    landed, sent_back, main = [], [], base
    for event in status["log"]:
        if event["event"] == "landed":
            landed += event["prs"]
            main = event["commit"]
        elif event["event"] == "ejected":
            # Does Git alone also conflict, on the main it was sent back from?
            merge = subprocess.run(
                ["git", "-C", str(bare), "merge-tree", "--write-tree", "--name-only",
                 "--no-messages", main, heads[event["pr"]]], capture_output=True, text=True,
            )
            sent_back.append({
                "pr": event["pr"], "reason": event["reason"], "main": main,
                "git_merge_tree_conflicts": merge.stdout.split("\n")[1:-1] if merge.returncode == 1 else [],
            })

    # The final main on its own, from a fresh clone.
    alone = home / "alone"
    sh("git", "clone", "-q", str(bare), str(alone))
    final_log = home / "final.jsonl"
    subprocess.run([sys.executable, str(Path(__file__).resolve()), "--run-test", str(final_log)],
                   cwd=alone, capture_output=True, env={**os.environ, "YONK_QUEUE_PRS": ""})
    final_test = json.loads(final_log.read_text().splitlines()[-1])

    runs = [json.loads(line) for line in tests.read_text().splitlines()]
    result = {
        "max_batch": batch,
        "run": number,
        "load_average_at_start": round(load, 2),
        "test_runs": len(runs),
        "runner_seconds": round(sum(r["seconds"] for r in runs), 2),
        "seconds_first_enqueue_to_last_landing": round(last_landing, 2) if last_landing else None,
        "landed": landed,
        "sent_back": sent_back,
        "not_landed_not_sent_back": sorted(set(heads) - set(landed) - {s["pr"] for s in sent_back}),
        "final_main": final,
        "final_main_tested_alone": {k: final_test[k] for k in ("exit", "seconds", "summary")},
        "changes": check_changes(bare, heads, final),
        "tests": runs,
        "queue_log": status["log"],
    }
    (args.out / f"{name}.json").write_text(json.dumps(result, indent=1) + "\n")
    # pytest's progress dots are left out of the saved output.
    (args.out / f"{name}.log").write_text(
        "".join(l for l in output if not re.match(r"\s*[\d.]+ [.sFEx]+\s+\[", l))
    )
    missing = [n for n in landed if not result["changes"].get(n, {}).get("head_is_ancestor_of_final_main")]
    ok = final_test["exit"] == 0 and not missing
    print(f"{name}: {len(landed)} landed, {len(sent_back)} sent back, {len(runs)} test runs, "
          f"{result['runner_seconds']} runner-s, {result['seconds_first_enqueue_to_last_landing']} s, "
          f"final main: {final_test['summary']}" + ("" if ok else "  FAILED CHECK"), flush=True)
    shutil.rmtree(home)
    return ok


def main() -> int:
    if len(sys.argv) == 3 and sys.argv[1] == "--run-test":
        return run_tests(sys.argv[2])
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("workdir", nargs="?", type=Path)
    parser.add_argument("--yonk", default=shutil.which("yonk"))
    parser.add_argument("--python", default="python3.12")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--batches", default="1,4,8")
    parser.add_argument("--out", type=Path, default=Path(__file__).resolve().parent / "results")
    args = parser.parse_args()
    if not args.yonk:
        parser.error("yonk is not on PATH: pass --yonk PATH")
    args.yonk = str(Path(args.yonk).resolve())
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    work = (args.workdir or Path(tempfile.mkdtemp(prefix="flask-queue."))).resolve()
    work.mkdir(parents=True, exist_ok=True)
    if any(work.iterdir()):
        parser.error(f"{work} is not empty")

    # Only the replay's own Git settings, and no queue or agent variables from outside.
    for key in list(os.environ):
        if key.startswith(("YONK_", "GIT_")):
            del os.environ[key]
    os.environ.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
                      GIT_AUTHOR_NAME="replay", GIT_AUTHOR_EMAIL="replay@example.invalid",
                      GIT_COMMITTER_NAME="replay", GIT_COMMITTER_EMAIL="replay@example.invalid")

    sh("git", "clone", "-q", "--mirror", REPO, str(work / "mirror.git"))
    workload = json.loads(git(work / "mirror.git", "show", f"{REF}:{WORKLOAD}"))
    pulls = sorted(workload["pullRequests"], key=lambda p: p["openingOrder"])
    base = workload["sharedBenchmarkBase"]

    sh(args.python, "-m", "venv", str(work / "venv"))
    os.environ["PATH"] = f"{work / 'venv' / 'bin'}{os.pathsep}{os.environ['PATH']}"
    os.environ["VIRTUAL_ENV"] = str(work / "venv")
    # Download the dependencies once, before anything is timed.
    sh("git", "clone", "-q", str(work / "mirror.git"), str(work / "warm"))
    git(work / "warm", "checkout", "-q", base)
    sh("python", "-m", "pip", "install", "-q", "-r", "benchmark/requirements.txt", cwd=work / "warm")

    machine = {
        "cpus": os.cpu_count(),
        "memory_gb": round(os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 2**30, 1),
        "platform": platform.platform(),
        "python": sh("python", "--version").strip(),
        "git": sh("git", "--version").strip(),
        "yonk": sh(args.yonk, "--version").strip(),
    }
    (args.out / "machine.json").write_text(json.dumps(machine, indent=1) + "\n")

    ok = True
    batches = [int(b) for b in args.batches.split(",")]
    # Settings take turns, so a busy stretch of the machine does not hit only one.
    for number in range(1, args.runs + 1):
        for batch in batches:
            ok &= one_run(args, work, pulls, base, batch, number)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
