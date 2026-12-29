#!/usr/bin/env python3
"""Measure how a repo's pull requests land, from GitHub's own history.

    measure.py --repo owner/name --since 2026-12-15 [--until 2026-12-24] [--out F]
    measure.py --from F              report again from a saved file, offline
    measure.py --compare A B         two saved periods side by side

A fetch saves the API answers it used to JSON and the report is computed from
that file, so a result can be repeated without the network. All calls are GETs.
The token comes from GH_TOKEN or GITHUB_TOKEN. See README.md for definitions
and limits. Python 3.11+ standard library only.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import statistics
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Callable, Iterable
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from pathlib import Path

SCHEMA = 1
MIN_PRS = 20  # fewer merged PRs than this is too few to compare
MAX_RESULTS = 1000  # GitHub returns at most this many runs for one query
WORKERS = 12  # about 700 requests a minute: under GitHub's 900 a minute limit

FAILED = {"failure", "timed_out", "startup_failure"}
BAD = FAILED | {"cancelled"}

# Annotations GitHub leaves on a job that its runner, not its tests, ended.
RUNNER_RE = re.compile(
    r"no space left on device|lost communication|shutdown signal|not acquired by runner", re.I)
# A job that runs past timeout-minutes is reported as cancelled, not timed_out.
TIMEOUT_RE = re.compile(r"exceeded the maximum execution time", re.I)
QUEUE_BRANCH_RE = re.compile(r"(?:^|/)pr-(\d+)-")

Get = Callable[[str], "dict | list"]


class MeasureError(Exception):
    """A problem to show the user without a traceback."""


# ---------------------------------------------------------------- time


def ts(s: str) -> int:
    """Seconds since the epoch; a date or time without a zone is UTC."""
    d = datetime.fromisoformat(s)
    return int((d if d.tzinfo else d.replace(tzinfo=timezone.utc)).timestamp())


def iso(t: int) -> str:
    return datetime.fromtimestamp(t, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


# ---------------------------------------------------------------- fetch


def api_get(path: str, token: str, retries: int = 5) -> dict | list:  # pragma: no cover - network
    """GET one API path. Sleeps until the reset when rate limited, then retries."""
    headers = {"Accept": "application/vnd.github+json", "User-Agent": "landing-bench"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request("https://api.github.com" + path, headers=headers, method="GET")
    attempt = 0
    while True:
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                return json.load(r)
        except urllib.error.HTTPError as e:
            after = e.headers.get("Retry-After")
            if e.code in (403, 429) and (after or e.headers.get("X-RateLimit-Remaining") == "0"):
                # Waiting is not a failure, so it doesn't use up a retry.
                wait = int(after) if after else int(e.headers.get("X-RateLimit-Reset", "0")) - int(time.time()) + 1
                print(f"rate limited, sleeping {max(5, wait)}s", file=sys.stderr)
                time.sleep(max(5, wait))
                continue
            if e.code < 500 or attempt >= retries:  # a plain 403 is access denied: no retry
                raise MeasureError(f"GitHub answered {e.code} for {path}") from None
        except (urllib.error.URLError, TimeoutError, ConnectionError, json.JSONDecodeError) as e:
            if attempt >= retries:
                raise MeasureError(f"no answer for {path}: {e}") from None
        attempt += 1
        time.sleep(2 ** attempt)


def q(path: str, **params: object) -> str:
    return path + "?" + urllib.parse.urlencode(params)


def paged(get: Get, path: str, key: str | None = None, **params: object) -> list[dict]:
    out: list[dict] = []
    page = 1
    while True:
        res = get(q(path, **params, per_page=100, page=page))
        items = res[key] if key else res
        out += items
        if len(items) < 100:
            return out
        page += 1


def fetch_runs(get: Get, path: str, start: int, end: int, each: Callable[..., Iterable] = map,
               **params: object) -> list[dict]:
    """Every run created in [start, end], both included, in whole seconds.
    A window too full for one query is halved; a run is never dropped quietly.
    `each` is `map`, or a pool's, to read the pages at the same time."""
    if start > end:
        return []
    params = {**params, "created": f"{iso(start)}..{iso(end)}"}
    for _ in range(3):
        first = get(q(path, **params, per_page=100, page=1))
        total = first["total_count"]
        if total >= MAX_RESULTS:
            if start == end:
                raise MeasureError(f"{total} runs were created in the second {iso(start)}: GitHub won't list them all")
            mid = (start + end) // 2
            params.pop("created")
            both = fetch_runs(get, path, start, mid, each, **params) + fetch_runs(get, path, mid + 1, end, each, **params)
            return list({r["id"]: r for r in both}.values())
        got = {r["id"]: r for r in first["workflow_runs"]}
        rest = [q(path, **params, per_page=100, page=page) for page in range(2, (total + 99) // 100 + 1)]
        for res in each(get, rest):
            got.update((r["id"], r) for r in res["workflow_runs"])
        if len(got) >= total:
            return list(got.values())
    raise MeasureError(f"GitHub listed {len(got)} of {total} runs for {params['created']}, three times over")


def slim_run(r: dict) -> dict:
    return {
        "id": r["id"], "path": r["path"].split("@")[0], "event": r["event"],
        "repo": (r.get("head_repository") or {}).get("full_name"), "branch": r["head_branch"],
        "sha": r["head_sha"], "created_at": r["created_at"], "updated_at": r["updated_at"],
        "attempt": r.get("run_attempt") or 1, "conclusion": r["conclusion"],
    }


def slim_job(j: dict) -> dict:
    return {
        "id": j["id"], "name": j["name"], "attempt": j.get("run_attempt") or 1, "conclusion": j["conclusion"],
        "started_at": j["started_at"], "completed_at": j["completed_at"],
        "runner": bool(j.get("runner_id")), "steps": len(j.get("steps") or []),
    }


def match_workflows(names: list[str], seen: set[str]) -> list[str]:
    """Full paths for the workflow names asked for. Each name must exist: one
    that never runs would leave every red commit red for ever."""
    out: list[str] = []
    for n in names:
        hits = sorted(p for p in seen if p == n or p.rsplit("/", 1)[-1] == n)
        if not hits:
            raise MeasureError(f"no workflow {n!r}; this repo has: {', '.join(sorted(seen)) or 'none'}")
        out += [p for p in hits if p not in out]
    return out


def sample_ids(runs: list[dict], size: int) -> list[int]:
    """An even, repeatable sample over (workflow, id) of the finished runs."""
    ids = [r["id"] for r in sorted(runs, key=lambda r: (r["path"], r["id"]))
           if r["conclusion"] and r["event"] != "schedule"]
    n = min(size, len(ids))
    return [ids[i * len(ids) // n] for i in range(n)]


def fetch_prs(get: Get, repo: str, base: str, since: int, until: int, now: int) -> list[dict]:
    """PRs merged into `base` in [since, until)."""
    found: dict[int, dict] = {}
    # The second pass catches a PR that was updated, and so moved to page 1,
    # while the first pass was past page 1.
    for stop in (since, now):
        page = 1
        while True:
            prs = get(q(f"/repos/{repo}/pulls", state="closed", sort="updated", direction="desc",
                        per_page=100, page=page))
            for p in prs:
                if p["merged_at"] and since <= ts(p["merged_at"]) < until and p["base"]["ref"] == base:
                    found[p["number"]] = {
                        "number": p["number"], "created_at": p["created_at"], "merged_at": p["merged_at"],
                        "repo": (p["head"].get("repo") or {}).get("full_name"), "branch": p["head"]["ref"]}
            if len(prs) < 100 or ts(prs[-1]["updated_at"]) < stop:
                break
            page += 1
    return [found[n] for n in sorted(found)]


def fetch(repo: str, since: int, until: int, workflows: list[str], get: Get,
          job_sample: int = 1000, now: int | None = None) -> dict:
    """Read what the report needs. `get` maps an API path to its parsed answer."""
    now = int(time.time()) if now is None else now
    until = min(until, now)
    if since >= until:
        raise MeasureError("--since must be before --until and in the past")
    base = f"/repos/{repo}"
    main = get(base)["default_branch"]

    with ThreadPoolExecutor(WORKERS) as pool:
        print("reading runs", file=sys.stderr)
        runs = {r["id"]: slim_run(r) for r in fetch_runs(get, f"{base}/actions/runs", since, until - 1, pool.map)}
        in_period = list(runs.values())
        seen = {w["path"] for w in paged(get, f"{base}/actions/workflows", "workflows")}
        required = match_workflows(workflows, seen | {r["path"] for r in in_period})
        # Main may have recovered after the period: read its required runs up to now.
        for path in required:
            name = urllib.parse.quote(path.rsplit("/", 1)[-1])
            for r in fetch_runs(get, f"{base}/actions/workflows/{name}/runs", until, now, pool.map,
                                branch=main, event="push"):
                runs[r["id"]] = slim_run(r)

        def earlier(r: dict) -> list[dict]:
            got = [get(f"{base}/actions/runs/{r['id']}/attempts/{k}") for k in range(1, r["attempt"])]
            return [{"attempt": a["run_attempt"], "conclusion": a["conclusion"], "updated_at": a["updated_at"]}
                    for a in got]

        rerun = [r for r in runs.values() if r["attempt"] > 1]
        attempts = {str(r["id"]): a for r, a in zip(rerun, pool.map(earlier, rerun))}

        red = {r["id"] for r in in_period if is_main_run(r, repo, main, required)
               and any(a["conclusion"] in BAD for a in [r, *attempts.get(str(r["id"]), [])])}
        sample = sample_ids(in_period, job_sample)

        def jobs_of(run_id: int) -> list[dict]:
            jobs = [slim_job(j) for j in paged(get, f"{base}/actions/runs/{run_id}/jobs", "jobs", filter="all")]
            if run_id in red:
                for j in jobs:
                    if j["conclusion"] in BAD:
                        notes = paged(get, f"{base}/check-runs/{j['id']}/annotations")
                        j["annotations"] = [(a["message"] or "")[:500] for a in notes]
            return jobs

        want = sorted(red | set(sample))
        print(f"reading jobs of {len(want)} runs", file=sys.stderr)
        jobs = {str(i): j for i, j in zip(want, pool.map(jobs_of, want))}

        prs = fetch_prs(get, repo, main, since, until, now)
        print(f"reading timelines of {len(prs)} pull requests", file=sys.stderr)

        def ready(p: dict) -> list[str]:
            events = paged(get, f"{base}/issues/{p['number']}/timeline")
            return [e["created_at"] for e in events if e.get("event") == "ready_for_review"]

        for p, r in zip(prs, pool.map(ready, prs)):
            p["ready"] = r

    return trim({
        "schema": SCHEMA, "repo": repo, "default_branch": main, "since": iso(since), "until": iso(until),
        "fetched_at": iso(now), "workflows": required, "sample": sample,
        "runs": [runs[i] for i in sorted(runs)], "attempts": attempts, "jobs": jobs, "prs": prs,
    })


def trim(data: dict) -> dict:
    """Drop what the report never reads: job ids, and the commit and end time
    of runs other than the required ones on main."""
    for r in data["runs"]:
        if not is_main_run(r, data["repo"], data["default_branch"], data["workflows"]):
            r.pop("sha", None)
            r.pop("updated_at", None)
    for jobs in data["jobs"].values():
        for j in jobs:
            j.pop("id", None)
    return data


def save(data: dict, path: Path) -> None:
    """Compact JSON with one record a line, moved into place when complete."""
    def dump(v: object) -> str:
        return json.dumps(v, separators=(",", ":"))

    parts = []
    for k, v in data.items():
        if isinstance(v, list) and v and isinstance(v[0], dict):
            body = "[\n" + ",\n".join(map(dump, v)) + "\n]"
        elif isinstance(v, dict) and v:
            body = "{\n" + ",\n".join(f"{dump(a)}:{dump(b)}" for a, b in v.items()) + "\n}"
        else:
            body = dump(v)
        parts.append(f"{dump(k)}:{body}")
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text("{\n" + ",\n".join(parts) + "\n}\n")
    tmp.replace(path)


def load(path: Path) -> dict:
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError) as e:
        raise MeasureError(f"can't read {path}: {e}") from None
    if not isinstance(data, dict) or data.get("schema") != SCHEMA:
        raise MeasureError(f"{path} is not a history saved by this version of measure.py")
    return data


# ---------------------------------------------------------------- compute


def div(a: float, b: float) -> float | None:
    return a / b if b else None


def p90(xs: list[int]) -> int | None:
    """Nearest rank: the smallest value that at least 90% of values don't exceed."""
    return sorted(xs)[-(-9 * len(xs) // 10) - 1] if xs else None


def is_main_run(r: dict, repo: str, main: str, required: list[str]) -> bool:
    return (r["event"] == "push" and r["branch"] == main and r["path"] in required
            and r["repo"] in (repo, None))


def attempts_of(data: dict, r: dict) -> list[dict]:
    """All finished attempts of a run, first to last. `end` is only known for
    required runs on main (see `trim`)."""
    last = {"attempt": r["attempt"], "conclusion": r["conclusion"], "updated_at": r.get("updated_at")}
    every = sorted([*data["attempts"].get(str(r["id"]), []), last], key=lambda a: a["attempt"])
    return [{**a, "end": ts(a["updated_at"]) if a["updated_at"] else None} for a in every if a["conclusion"]]


def cause(attempt: dict, jobs: list[dict]) -> str:
    """Why an attempt is bad: 'tests', 'machine' or 'cancelled'. Anything
    unexplained is 'tests', so a real failure is never filed under the runner."""
    if attempt["conclusion"] == "startup_failure":
        return "machine"
    if attempt["conclusion"] == "timed_out":
        return "tests"
    by_machine = []
    for j in jobs:
        if j["attempt"] != attempt["attempt"]:
            continue
        notes = "\n".join(j.get("annotations", []))
        if j["conclusion"] in FAILED or (j["conclusion"] == "cancelled" and TIMEOUT_RE.search(notes)):
            no_machine = j["conclusion"] == "failure" and not j["runner"] and not j["steps"]
            by_machine.append(no_machine or bool(RUNNER_RE.search(notes)))
    if by_machine:
        return "machine" if all(by_machine) else "tests"
    return "cancelled" if attempt["conclusion"] == "cancelled" else "tests"


def main_health(data: dict) -> dict:
    required, now = data["workflows"], ts(data["fetched_at"])
    since, until = ts(data["since"]), ts(data["until"])
    runs = sorted((r for r in data["runs"] if is_main_run(r, data["repo"], data["default_branch"], required)),
                  key=lambda r: (ts(r["created_at"]), r["id"]))
    commits: dict[str, list[dict]] = {}  # in the order main received them
    for r in runs:
        commits.setdefault(r["sha"], []).append(r)
    created: dict[str, list[int]] = {}
    for r in runs:
        created.setdefault(r["path"], []).append(ts(r["created_at"]))

    def green_at(rs: list[dict]) -> int | None:
        """When every required workflow had passed on this commit."""
        moments = []
        for path in required:
            tries = [a for r in rs if r["path"] == path for a in attempts_of(data, r)]
            failed = [a["end"] for a in tries if a["conclusion"] in FAILED]
            passed = [a["end"] for a in tries if a["conclusion"] == "success"
                      and (not failed or a["end"] > min(failed))]
            if not passed:
                return None
            moments.append(min(passed))
        return max(moments)

    def first_bad(rs: list[dict]) -> tuple[str, int] | None:
        """The worst cause on this commit and when it first struck."""
        found: dict[str, int] = {}
        for r in rs:
            tries = attempts_of(data, r)
            for i, a in enumerate(tries):
                if a["conclusion"] not in BAD:
                    continue
                why = cause(a, data["jobs"].get(str(r["id"]), []))
                if why == "cancelled":
                    if any(b["conclusion"] == "success" for b in tries[:i]):
                        continue  # a cancelled rerun doesn't undo a pass
                    newer = any(ts(r["created_at"]) < t <= a["end"] for t in created[r["path"]])
                    why = "replaced" if newer else "cancelled"
                found[why] = min(a["end"], found.get(why, a["end"]))
        for why in ("tests", "machine", "cancelled", "replaced"):
            if why in found:
                return why, found[why]
        return None

    counted = 0
    reds: list[dict] = []
    recovery: int | None = None  # earliest green among this commit and later ones
    for sha, rs in reversed(commits.items()):
        green = green_at(rs)
        if green is not None:
            recovery = green if recovery is None else min(green, recovery)
        if not since <= ts(rs[0]["created_at"]) < until:
            continue
        if any(a["conclusion"] in BAD | {"success"} for r in rs for a in attempts_of(data, r)):
            counted += 1
        if bad := first_bad(rs):
            why, start = bad
            reds.append({"sha": sha, "cause": why, "red_at": iso(start),
                         "seconds": None if recovery is None else max(0, recovery - start),
                         "still_red": now - start if recovery is None else None})
    reds.reverse()

    def group(causes: set[str]) -> dict:
        rs = [r for r in reds if r["cause"] in causes]
        fixed = [r["seconds"] for r in rs if r["seconds"] is not None]
        return {
            "commits": len(rs) if counted else None, "share": div(len(rs), counted), "recovered": len(fixed),
            "median": statistics.median(fixed) if fixed else None, "longest": max(fixed, default=None),
            "still_red": [r for r in rs if r["seconds"] is None],
        }

    runner = group({"machine", "cancelled", "replaced"})
    for why in ("machine", "cancelled", "replaced"):
        runner[why] = sum(r["cause"] == why for r in reds) if counted else None
    return {"commits": counted, "tests": group({"tests"}), "runner": runner}


def run_minutes(jobs: list[dict]) -> float:
    """Job time in minutes. A partial rerun lists the jobs it didn't run again
    as copies with the same times, so those count once."""
    spans = {(j["name"], j["started_at"], j["completed_at"]) for j in jobs if j["started_at"] and j["completed_at"]}
    return sum(max(0, ts(b) - ts(a)) for _, a, b in spans) / 60


def ci_cost(data: dict, runs: list[dict], prs: int) -> dict:
    ids = {r["id"] for r in runs}
    sampled = [run_minutes(data["jobs"][str(i)]) for i in data["sample"] if i in ids]
    mean = statistics.fmean(sampled) if sampled else None
    return {"prs": prs, "runs": len(runs), "sampled": len(sampled), "runs_per_pr": div(len(runs), prs),
            "minutes_per_pr": None if mean is None or not prs else mean * len(runs) / prs}


def compute(data: dict) -> dict:
    """Every number in the report, from a saved history alone."""
    since, until = ts(data["since"]), ts(data["until"])
    days = (until - since) / 86400
    prs = data["prs"]
    runs = [r for r in data["runs"] if since <= ts(r["created_at"]) < until and r["event"] != "schedule"]

    # A PR's own runs are only complete if it was opened inside the period.
    whole = [p for p in prs if p["repo"] and ts(p["created_at"]) >= since]
    numbers = {p["number"] for p in whole}
    by_branch: dict[tuple, list[tuple[int, int]]] = {}
    for p in whole:
        by_branch.setdefault((p["repo"], p["branch"]), []).append((ts(p["created_at"]), ts(p["merged_at"])))
    own = []
    for r in runs:
        if r["event"] == "merge_group":
            m = QUEUE_BRANCH_RE.search(r["branch"] or "")
            mine = bool(m) and int(m.group(1)) in numbers
        else:
            at = ts(r["created_at"])
            mine = any(a <= at <= b for a, b in by_branch.get((r["repo"], r["branch"]), ()))
        if mine:
            own.append(r)

    waits = []
    for p in prs:
        ready = [t for t in map(ts, p["ready"]) if t <= ts(p["merged_at"])]
        waits.append(ts(p["merged_at"]) - (max(ready) if ready else ts(p["created_at"])))

    reruns = passed = 0
    for r in runs:
        tries = attempts_of(data, r)
        for a, b in zip(tries, tries[1:]):
            if a["conclusion"] in FAILED and b["attempt"] == a["attempt"] + 1:
                reruns += 1
                passed += b["conclusion"] == "success"

    return {
        "repo": data["repo"], "since": data["since"], "until": data["until"], "fetched_at": data["fetched_at"],
        "workflows": data["workflows"], "days": days, "merged_prs": len(prs), "enough": len(prs) >= MIN_PRS,
        "main": main_health(data),
        "ci_all": ci_cost(data, runs, len(prs)), "ci_own": ci_cost(data, own, len(whole)),
        "wait": {"median": statistics.median(waits) if waits else None, "p90": p90(waits)},
        "merged_per_day": div(len(prs), days),
        "flaky": {"reruns": reruns, "passed": passed, "share": div(passed, reruns)},
    }


# ---------------------------------------------------------------- output


def num(x: float | None, digits: int = 1) -> str:
    return "n/a" if x is None else f"{x:.{digits}f}"


def pct(x: float | None) -> str:
    return "n/a" if x is None else f"{100 * x:.1f}%"


def dur(s: float | None) -> str:
    if s is None:
        return "n/a"
    s = round(s)
    if s < 60:
        return f"{s}s"
    if s < 3600:
        return f"{s // 60}m {s % 60:02d}s"
    if s < 86400:
        return f"{s // 3600}h {s % 3600 // 60:02d}m"
    return f"{s // 86400}d {s % 86400 // 3600:02d}h"


def rows(m: dict) -> list[tuple[str, str]]:
    main, everything, own, flaky = m["main"], m["ci_all"], m["ci_own"], m["flaky"]

    def red(g: dict) -> str:
        return "n/a" if g["commits"] is None else f"{g['commits']} ({pct(g['share'])})"

    def count(x: int | None) -> str:
        return "n/a" if x is None else str(x)

    def still(g: dict) -> str:
        return "n/a" if g["commits"] is None else str(len(g["still_red"]))

    tests, runner = main["tests"], main["runner"]
    return [
        ("days", num(m["days"])),
        ("merged PRs", str(m["merged_prs"])),
        ("merged PRs per day", num(m["merged_per_day"])),
        ("ready to merged, median", dur(m["wait"]["median"])),
        ("ready to merged, 90th percentile", dur(m["wait"]["p90"])),
        ("main commits, required run ended", str(main["commits"])),
        ("main red, failing tests: commits", red(tests)),
        ("  time to green, median", dur(tests["median"])),
        ("  time to green, longest", dur(tests["longest"])),
        ("  never green again", still(tests)),
        ("main without a result, runner: commits", red(runner)),
        ("  machine failed", count(runner["machine"])),
        ("  cancelled, replaced by a newer push", count(runner["replaced"])),
        ("  cancelled, other", count(runner["cancelled"])),
        ("  time to green, median", dur(runner["median"])),
        ("  time to green, longest", dur(runner["longest"])),
        ("  never green again", still(runner)),
        ("CI runs per merged PR, all CI", num(everything["runs_per_pr"])),
        ("CI minutes per merged PR, all CI", num(everything["minutes_per_pr"])),
        ("  runs, and how many were timed", f"{everything['runs']}, {everything['sampled']}"),
        ("CI runs per merged PR, its own", num(own["runs_per_pr"])),
        ("CI minutes per merged PR, its own", num(own["minutes_per_pr"])),
        ("  runs, and how many were timed", f"{own['runs']}, {own['sampled']}"),
        ("  PRs opened and merged in the period", str(own["prs"])),
        ("reruns after a failure", str(flaky["reruns"])),
        ("  passed on the same commit (flaky)", pct(flaky["share"])),
    ]


def days_and_prs(m: dict) -> str:
    return f"{num(m['days'])} days, {m['merged_prs']} merged PRs"


def report(m: dict) -> str:
    out = [days_and_prs(m)]
    if not m["enough"]:
        out.append("too few to compare")
    out += [f"{m['repo']}, {m['since']} to {m['until']}, read {m['fetched_at']}",
            f"required workflows: {', '.join(m['workflows'])}", ""]
    out += [f"{a:<42}{b}" for a, b in rows(m)]
    for title, key in (("failing tests", "tests"), ("runner", "runner")):
        for r in m["main"][key]["still_red"]:
            out.append(f"still red after {dur(r['still_red'])}: {r['sha'][:10]} ({title}, since {r['red_at']})")
    return "\n".join(out) + "\n"


def compare(a: dict, b: dict) -> str:
    out = [f"A: {days_and_prs(a)}; B: {days_and_prs(b)}"]
    if not (a["enough"] and b["enough"]):
        out.append("too few to compare")
    if a["repo"] != b["repo"]:
        out.append("warning: A and B are different repos")
    if sorted(a["workflows"]) != sorted(b["workflows"]):
        out.append("warning: A and B count different workflows as required")
    for name, m in (("A", a), ("B", b)):
        out.append(f"{name}: {m['repo']}, {m['since']} to {m['until']}, required: {', '.join(m['workflows'])}")
    out += ["", f"{'':<42}{'A':<16}B"]
    out += [f"{la:<42}{va:<16}{vb}" for (la, va), (_, vb) in zip(rows(a), rows(b))]
    return "\n".join(out) + "\n"


def when(s: str) -> int:
    try:
        return ts(s)
    except ValueError:
        raise argparse.ArgumentTypeError(f"{s!r} is not a date like 2026-12-15") from None


def repo_name(s: str) -> str:
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", s):
        raise argparse.ArgumentTypeError(f"{s!r} is not owner/name")
    return s


def main(argv: list[str] | None = None, get: Get | None = None) -> int:
    ap = argparse.ArgumentParser(description="Measure how a repo's pull requests land.")
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument("--repo", type=repo_name, metavar="OWNER/NAME", help="read this repo from GitHub")
    mode.add_argument("--from", dest="saved", type=Path, metavar="F", help="report from a saved file, offline")
    mode.add_argument("--compare", nargs=2, type=Path, metavar=("A", "B"), help="two saved files side by side")
    ap.add_argument("--since", type=when, metavar="DATE", help="first day, UTC (needed with --repo)")
    ap.add_argument("--until", type=when, metavar="DATE", help="stop at the start of this day, UTC (default: now)")
    ap.add_argument("--workflow", action="append", metavar="NAME",
                    help="a workflow that must pass on main; repeat for more (default: ci.yml)")
    ap.add_argument("--out", type=Path, metavar="F", help="where to save the history")
    ap.add_argument("--job-sample", type=int, default=1000, metavar="N",
                    help="how many runs to read job times for (default: 1000)")
    a = ap.parse_args(argv)
    if a.repo and a.since is None:
        ap.error("--repo needs --since")
    if a.job_sample < 0:
        ap.error("--job-sample can't be negative")
    try:
        if a.compare:
            print(compare(*(compute(load(p)) for p in a.compare)), end="")
            return 0
        path = a.saved
        if a.repo:
            if get is None:
                token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN") or ""
                get = lambda p: api_get(p, token)  # noqa: E731
            until = int(time.time()) if a.until is None else a.until
            data = fetch(a.repo, a.since, until, a.workflow or ["ci.yml"], get, a.job_sample)
            path = a.out or Path(f"landing-{a.repo.replace('/', '-')}-{data['since'][:10]}-{data['until'][:10]}.json")
            save(data, path)
            print(f"saved {path}", file=sys.stderr)
        print(report(compute(load(path))), end="")
    except MeasureError as e:
        print(f"measure.py: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
