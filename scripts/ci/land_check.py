#!/usr/bin/env python3
"""The check before a commit lands on main: the tests on GitHub's own machines (landing.yml).

    FLEET_COMMIT=<commit> python3 scripts/ci/land_check.py

Whoever lands makes the commit first and names it in FLEET_COMMIT. It is pushed to a branch
land/<task>-<commit>, which starts landing.yml there, and that commit is what goes on main after
it passed. In this order:

1. Formatting, here, so that a stray space doesn't cost a run.
2. Only clippy, here, when this change already passed in full and main has since moved only in
   files it doesn't touch. Peers land all the time.
3. A turn: changes to the same files are checked one at a time, since all but the first would
   have to be checked again. The one whose task had its first run on GitHub the longest ago goes
   first, also when its landing was started again since. Exit code 75 means that main moved in
   them: take it in, try again.
4. landing.yml, about 10 minutes.

Without FLEET_COMMIT, or with uncommitted changes, it runs scripts/ci/fast-gate.sh.
"""
from __future__ import annotations

import datetime as dt
import json
import os
import re
import signal
import subprocess
import sys
import time

WORKFLOW = "landing.yml"
CLEANUP = "delete the branch"   # the name of its last job, which says nothing about the code
AGAIN = 75        # EX_TEMPFAIL
WAIT_MIN = 15     # without a run so far: then it starts one, which gives it a place in the line
YOUNG_S = 180     # a run this young makes way for a change that has waited longer
STUCK_S = 25 * 60 # and so does one that takes longer than nearly all do
LINE_H = 24       # how far back the line looks for a task's first run
LANDING_S = 180   # from a passed check to the push
RUN_MIN = 40      # waiting for free machines included
POLL_S = 15
STEP_BACK = "step back"


def git(*args: str) -> str:
    return subprocess.run(["git", *args], check=True, stdout=subprocess.PIPE, text=True).stdout.strip()


def gh(path: str, method: str = "GET", raw: bool = False):
    """GitHub's answer, or None when it can't be had at the moment."""
    r = subprocess.run(["gh", "api", "-X", method, path], capture_output=True, text=True)
    if r.returncode:
        return None
    return r.stdout if raw else json.loads(r.stdout or "{}")


def files(old: str, new: str) -> set[str]:
    return set(filter(None, git("diff", "--name-only", "--no-renames", "-z", old, new).split("\0")))


def patch_id(base: str, commit: str) -> str:
    diff = subprocess.run(["git", "diff", base, commit], check=True, stdout=subprocess.PIPE).stdout
    out = subprocess.run(["git", "patch-id", "--stable"], check=True, input=diff, stdout=subprocess.PIPE).stdout
    return out.decode().split(" ")[0]


def say(text: str) -> None:
    print("land: " + text, flush=True)


def failure(log: str) -> str:
    """What failed in a job's log: the tests by name and the first of their output, or the last errors."""
    lines = [re.sub(r"^\ufeff?\S+Z ", "", line) for line in log.splitlines()]
    tests = [m[1] or m[2] for m in (re.match(r"test (.+?) \.\.\. FAILED|(?:FAIL|ERROR): (\S+)", line) for line in lines) if m]
    if tests:
        at = next((n for n, line in enumerate(lines) if re.match(r"---- .* stdout ----|(FAIL|ERROR): ", line)), None)
        shown = lines[at:at + 20] if at is not None else []
        return "these tests fail: " + ", ".join(dict.fromkeys(tests)) + "\n" + "\n".join(shown)
    errors = [n for n, line in enumerate(lines) if re.match(r"error|##\[error\]", line)]
    return "\n".join(lines[errors[0]:errors[0] + 25] if errors else lines[-20:])


def age(time: str) -> float:
    """Seconds since a time as GitHub writes it."""
    return (dt.datetime.now(dt.timezone.utc) - dt.datetime.fromisoformat(time.replace("Z", "+00:00"))).total_seconds()


def task_of(run: dict) -> str | None:
    branch = str(run["head_branch"])
    return branch.removeprefix("land/").rpartition("-")[0] if branch.startswith("land/") else None


class Landing:
    def __init__(self, commit: str, task: str, slug: str, url: str, api=gh, sleep=time.sleep, clock=time.monotonic):
        self.commit, self.task, self.url = commit, task, url
        self.api, self.sleep, self.clock = api, sleep, clock
        self.actions = f"repos/{slug}/actions"
        self.base = git("rev-parse", commit + "^")
        self.mine = files(self.base, commit)
        self.branch = f"land/{task}-{commit[:8]}"
        self.stamp = git("rev-parse", "--path-format=absolute", "--git-path", "landing-passed")
        self.run = None
        self.seen: dict[str, set[str]] = {}
        self.first: dict[str, int] = {}   # each task's first run: the lower its number, the longer it has waited
        self.line_read = False

    # A change that passed before, on a slightly older main.
    def passed_before(self) -> bool:
        try:
            with open(self.stamp) as f:
                old, patch = f.read().split()
            git("merge-base", "--is-ancestor", old, self.base)
        except (OSError, ValueError, subprocess.CalledProcessError):
            return False
        return patch == patch_id(self.base, self.commit) and not files(old, self.base) & self.mine

    def passed(self) -> None:
        with open(self.stamp, "w") as f:
            f.write(f"{self.base} {patch_id(self.base, self.commit)}\n")

    def look(self) -> None:
        """Ends with AGAIN when main has moved in a file of this change."""
        try:
            git("fetch", "-q", "origin", "main")
            both = files(self.base, "origin/main") & self.mine
        except subprocess.CalledProcessError:
            return   # no network for a moment: the push finds out
        if both:
            say(f"nothing is wrong with your work. A peer just landed a change to {', '.join(sorted(both)[:3])}, "
                "so main must go in before the check. If landing ends here, run the same command again.")
            raise SystemExit(AGAIN)

    def note(self, runs: list[dict]) -> None:
        for run in runs:
            if task := task_of(run):
                self.first[task] = min(run["id"], self.first.get(task, run["id"]))

    def read_line(self) -> None:
        """Every task's first run, from GitHub, so that a landing that was started again keeps its place."""
        since = (dt.datetime.now(dt.timezone.utc) - dt.timedelta(hours=LINE_H)).strftime("%Y-%m-%dT%H:%M:%SZ")
        for page in range(1, 11):   # GitHub gives no more than 1000
            answer = self.api(f"{self.actions}/workflows/{WORKFLOW}/runs?created=%3E%3D{since}&per_page=100&page={page}")
            if answer is None:
                return   # the next look tries again
            runs = answer.get("workflow_runs") or []
            self.note(runs)
            if len(runs) < 100:
                break
        self.line_read = True

    def place(self) -> float:
        """This task's first run. Without one it is behind everyone."""
        return min(self.first.get(self.task, float("inf")), self.run["id"] if self.run else float("inf"))

    def peer(self) -> str | None:
        """A task with a file in common whose run goes before this change."""
        runs = (self.api(f"{self.actions}/workflows/{WORKFLOW}/runs?per_page=40") or {}).get("workflow_runs") or []
        self.note(runs)
        if not self.line_read:
            self.read_line()
        for run in runs:
            task, sha = task_of(run), run["head_sha"]
            if not task or task == self.task or not self.counts(run) or not self.goes_first(run, task):
                continue
            if sha not in self.seen:
                self.seen[sha] = set()   # also when its commit can't be had: then nobody waits for it
                try:
                    git("fetch", "-q", "origin", sha)
                    self.seen[sha] = files(sha + "^", sha)
                except subprocess.CalledProcessError:
                    pass
            if self.seen[sha] & self.mine:
                return task
        return None

    def goes_first(self, run: dict, task: str) -> bool:
        """Of two that run, the one that has waited longest goes on, so that they never both stop or
        both go on. One that hasn't started yet also leaves a run alone that is well on its way."""
        if self.first[task] < self.place():
            return True
        return not self.run and (run["status"] == "completed" or YOUNG_S < age(run["created_at"]) < STUCK_S)

    def counts(self, run: dict) -> bool:
        if run["status"] != "completed":
            return True
        return run["conclusion"] == "success" and age(run["updated_at"]) < LANDING_S

    def wait(self) -> None:
        began, told = self.clock(), None
        while True:
            self.look()
            peer = self.peer()
            if not peer:
                return
            if self.task not in self.first and self.clock() - began > WAIT_MIN * 60:
                return say(f"waited {WAIT_MIN} minutes for {peer}; starting a run to get a place in the line")
            if peer != told:
                say(f"{peer} changes the same files and is being checked, so this one waits")
                told = peer
            self.sleep(POLL_S)

    def cancel(self) -> None:
        if self.run and self.run["status"] != "completed":
            self.api(f"{self.actions}/runs/{self.run['id']}/cancel", "POST")

    def check(self) -> str | None:
        """None when everything passed on GitHub, else what didn't. STEP_BACK when a change that has
        waited longer runs too: all that waited for one change start together once it has landed."""
        subprocess.run(["git", "push", "-q", "--force", self.url, f"{self.commit}:refs/heads/{self.branch}"], check=True)
        began = self.clock()
        while True:
            self.sleep(POLL_S)
            runs = (self.api(f"{self.actions}/workflows/{WORKFLOW}/runs?head_sha={self.commit}&branch={self.branch}&per_page=1") or {}).get("workflow_runs")
            self.run = runs[0] if runs else self.run
            if self.run:
                jobs = (self.api(f"{self.actions}/runs/{self.run['id']}/jobs?per_page=50") or {}).get("jobs") or []
                jobs = [j for j in jobs if j["name"] != CLEANUP]
                bad = next((j for j in jobs if j["conclusion"] in ("failure", "timed_out")), None)
                if bad:
                    log = self.api(f"{self.actions}/jobs/{bad['id']}/logs", raw=True)
                    if log or self.run["status"] == "completed":   # the log can take a moment
                        self.cancel()
                        return f"{bad['name']}: {failure(log or '') or bad['html_url']}"
                elif any(j["name"] == "passed" and j["conclusion"] == "success" for j in jobs):
                    return None
                elif self.run["status"] == "completed":
                    return f"GitHub ended the run without an answer ({self.run['conclusion']}). Land again."
            self.look()
            # Each time, since one that has waited longer can start a little later than this one.
            if self.run and (first := self.peer()):
                say(f"{first} changes the same files and has waited longer, so this one waits")
                self.note([{**self.run, "head_branch": self.branch}])
                self.cancel()
                self.run = None
                self.branch += "r"   # a commit that is pushed to the same branch again starts nothing
                return STEP_BACK
            if self.clock() - began > RUN_MIN * 60:
                self.cancel()
                return f"no answer from GitHub in {RUN_MIN} minutes. That is no fault of your work: land again later."


def main() -> int:
    top = git("rev-parse", "--show-toplevel")
    os.chdir(top)
    commit = os.environ.get("FLEET_COMMIT")
    if not commit or git("status", "--porcelain"):
        say("no commit to land, so only the tests for the changed files")
        return subprocess.run(["bash", "scripts/ci/fast-gate.sh"]).returncode
    if code := subprocess.run(["cargo", "fmt", "--all", "--", "--check"]).returncode:
        say("run `cargo fmt --all` and commit")
        return code
    url = git("config", "remote.origin.url")
    slug = "/".join(url.removesuffix("/").removesuffix(".git").replace(":", "/").split("/")[-2:])
    landing = Landing(commit, os.path.basename(top), slug, url)
    if landing.passed_before():
        say("this change passed in full, and main has moved only in other files since, so only clippy")
        return subprocess.run(["cargo", "clippy", "--workspace", "--all-targets", "--locked", "--", "-D", "warnings"]).returncode
    try:
        why = STEP_BACK
        while why == STEP_BACK:
            landing.wait()
            say("the full check, on GitHub")
            why = landing.check()
    except SystemExit:   # told to stop, or main moved: GitHub must not go on without us
        landing.cancel()
        raise
    if why:
        say(why)
        return 1
    landing.passed()
    say("GitHub says OK")
    return 0


def stop(*_) -> None:
    raise SystemExit(143)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, stop)   # comes before a hard stop, with a few seconds between them
    sys.exit(main())
