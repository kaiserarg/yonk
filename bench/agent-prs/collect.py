#!/usr/bin/env python3
"""Collect merges of agent-written pull requests into bench/agent-prs/corpus.toml.

Two sources:

* ``git`` (default, no GitHub API): clone each repo in repos.toml without
  blobs or trees, then find
    - real merge commits ``Merge pull request #N from owner/<agent>/...``
      (branch prefix) or whose merged-in commits carry an agent marker, and
    - squash merges ``... (#N)`` whose message or author carries an agent
      marker; the PR head is read from ``refs/pull/N/head`` with plain git.
* ``api`` (run by hand only, needs GITHUB_TOKEN): list merged PRs (or, with
  ``--append``, search for Codex and Devin PRs) through the
  GitHub REST API, classify them with ``classify_pr`` and resolve them with
  the same git code.

``--pairs`` instead picks pairs of agent PRs that were open at the same time and
writes them as [[pair]] entries, next to the [[merge]] entries it leaves alone.
``--stats`` prints the README's count tables.

The benchmark never runs this script: it reads corpus.toml offline.
Python 3.11+ standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field, replace
from datetime import datetime, timezone
from pathlib import Path
from typing import Callable, Iterable, Iterator

HERE = Path(__file__).resolve().parent
AGENTS = ("codex", "copilot", "claude-code", "devin", "cursor")
LANGS = ("ts", "js", "python", "go")
SHA_RE = re.compile(r"^[0-9a-f]{40}$")

# ---------------------------------------------------------------- classification
#
# Every rule names one agent. Rules are deliberately narrow: a false positive
# (a human PR labelled as agent-written) is worse for the corpus than a miss.

# GitHub logins that open PRs for an agent. Apps show up as "<name>[bot]";
# the Copilot coding agent shows up as login "Copilot" with type "Bot". A
# login without "[bot]" only counts when the API says the account is a Bot, so
# a human who happens to be called "claude" or "cursor" is not matched.
BOT_LOGINS = {
    "copilot": "copilot",
    "copilot-swe-agent": "copilot",
    "devin-ai-integration": "devin",
    "chatgpt-codex-connector": "codex",
    "claude": "claude-code",
    "cursor": "cursor",
}


def _bot_login(user: dict) -> str | None:
    login = (user.get("login") or "").lower()
    if login.endswith("[bot]"):
        return login[: -len("[bot]")]
    return login if user.get("type") == "Bot" else None


# Branch prefixes the agents create (Copilot coding agent, Codex cloud,
# Claude Code on the web / GitHub action, Devin, Cursor background agents).
# Only an exact leading path segment counts: "copilot-chat-fix" is a human.
BRANCH_RE = re.compile(r"^(copilot|codex|claude|devin|cursor)/")
BRANCH_AGENT = {
    "copilot": "copilot",
    "codex": "codex",
    "claude": "claude-code",
    "devin": "devin",
    "cursor": "cursor",
}

# Markers in commit messages or PR bodies.
# 175728472+Copilot (review suggestions, Autofix) is NOT the coding agent and
# is deliberately absent; only 198982749+Copilot is.
TEXT_MARKERS: tuple[tuple[re.Pattern[str], str], ...] = (
    (re.compile(r"198982749\+Copilot@users\.noreply\.github\.com", re.I), "copilot"),
    (re.compile(r"devin-ai-integration", re.I), "devin"),
    (re.compile(r"app\.devin\.ai/sessions/", re.I), "devin"),
    (re.compile(r"co-authored-by:\s*codex\s*<noreply@openai\.com>", re.I), "codex"),
    (re.compile(r"chatgpt\.com/codex/tasks/", re.I), "codex"),
    (re.compile(r"co-authored-by:[^\n<]*<noreply@anthropic\.com>", re.I), "claude-code"),
    (re.compile(r"generated with \[claude code\]", re.I), "claude-code"),
    (re.compile(r"cursoragent@cursor\.com", re.I), "cursor"),
)

# Commit author emails that belong to an agent.
AUTHOR_EMAILS: tuple[tuple[re.Pattern[str], str], ...] = (
    (re.compile(r"^198982749\+copilot@users\.noreply\.github\.com$", re.I), "copilot"),
    (re.compile(r"\+devin-ai-integration\[bot\]@users\.noreply\.github\.com$", re.I), "devin"),
    (re.compile(r"\+chatgpt-codex-connector\[bot\]@users\.noreply\.github\.com$", re.I), "codex"),
    (re.compile(r"\+claude\[bot\]@users\.noreply\.github\.com$", re.I), "claude-code"),
    (re.compile(r"^cursoragent@cursor\.com$", re.I), "cursor"),
)

MERGE_SUBJECT_RE = re.compile(r"^Merge pull request #(\d+) from [^/\s]+/(\S+)")
SQUASH_SUBJECT_RE = re.compile(r"\(#(\d+)\)\s*$")


def classify_branch(branch: str) -> str | None:
    m = BRANCH_RE.match(branch or "")
    return BRANCH_AGENT[m.group(1)] if m else None


def classify_text(text: str) -> tuple[str, str] | None:
    """Return (agent, signal) for the first marker found in a message or PR body."""
    for pat, agent in TEXT_MARKERS:
        m = pat.search(text or "")
        if m:
            return agent, "text:" + m.group(0).strip()[:60]
    return None


def classify_commit(author_email: str, message: str) -> tuple[str, str] | None:
    """Classify one git commit by its author email, then its message."""
    for pat, agent in AUTHOR_EMAILS:
        if pat.search(author_email or ""):
            return agent, "author:" + author_email
    return classify_text(message)


def classify_pr(pr: dict) -> tuple[str, str] | None:
    """Classify a GitHub REST API pull-request object (GET /repos/o/r/pulls).

    Order: PR author login, head branch prefix, PR body markers.
    """
    login = _bot_login(pr.get("user") or {})
    if login in BOT_LOGINS:
        return BOT_LOGINS[login], "login:" + login
    head = pr.get("head") or {}
    agent = classify_branch(head.get("ref") or "")
    if agent:
        return agent, "branch:" + head["ref"]
    return classify_text(pr.get("body") or "")


# ---------------------------------------------------------------- corpus model


@dataclass
class Entry:
    repo: str
    lang: str
    agent: str
    kind: str  # "merge" (real merge commit) or "squash" (squash merge + PR head)
    pr: int
    merge: str  # commit whose tree is the expected merge result
    parents: list[str]  # [ours (target branch), theirs (PR side)]
    base: str  # merge-base of the parents
    signal: str  # why the PR was classified as agent-written
    extra: dict = field(default_factory=dict)


def _q(s: str) -> str:
    return json.dumps(s)  # JSON strings are valid TOML basic strings


def dump_corpus(entries: Iterable[Entry], header: str = "") -> str:
    out = []
    if header:
        out += ["# " + line if line else "#" for line in header.splitlines()]
        out.append("")
    for e in entries:
        out += [
            "[[merge]]",
            f"repo = {_q(e.repo)}",
            f"lang = {_q(e.lang)}",
            f"agent = {_q(e.agent)}",
            f"kind = {_q(e.kind)}",
            f"pr = {e.pr}",
            f"merge = {_q(e.merge)}",
            f"parents = [{_q(e.parents[0])}, {_q(e.parents[1])}]",
            f"base = {_q(e.base)}",
            f"signal = {_q(e.signal)}",
            "",
        ]
    return "\n".join(out)


def validate_entry(e: dict) -> list[str]:
    """Problems with one corpus entry (empty list = valid)."""
    errs = []
    repo = e.get("repo")
    if not isinstance(repo, str) or not re.fullmatch(r"[\w.-]+/[\w.-]+", repo):
        errs.append(f"bad repo {repo!r}")
    for key in ("merge", "base"):
        if not isinstance(e.get(key), str) or not SHA_RE.match(e[key]):
            errs.append(f"bad {key} sha {e.get(key)!r}")
    ps = e.get("parents")
    if not (isinstance(ps, list) and len(ps) == 2 and all(isinstance(p, str) and SHA_RE.match(p) for p in ps)):
        errs.append(f"parents must be two full shas, got {ps!r}")
    elif ps[0] == ps[1] or e.get("merge") in ps:
        errs.append("parents must be distinct and differ from merge")
    elif e.get("base") in ps:
        errs.append("trivial merge: base equals a parent")
    if e.get("agent") not in AGENTS:
        errs.append(f"unknown agent {e.get('agent')!r}")
    if e.get("lang") not in LANGS:
        errs.append(f"unknown lang {e.get('lang')!r}")
    if e.get("kind") not in ("merge", "squash"):
        errs.append(f"unknown kind {e.get('kind')!r}")
    if not isinstance(e.get("pr"), int) or e["pr"] <= 0:
        errs.append(f"bad pr {e.get('pr')!r}")
    return errs


def load_corpus(path: Path) -> list[dict]:
    with open(path, "rb") as f:
        return tomllib.load(f).get("merge", [])


# ---------------------------------------------------------------- git plumbing


def git_env() -> dict[str, str]:
    """The caller's environment without user or system git config, so a local
    setting (merge.conflictStyle, diff.renames, ...) cannot change a result.
    Auto-gc is off: every lazy fetch of a partial clone would consider one."""
    n = int(os.environ.get("GIT_CONFIG_COUNT") or 0)
    return {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1", "GIT_ATTR_NOSYSTEM": "1",
            "GIT_CONFIG_COUNT": str(n + 1), f"GIT_CONFIG_KEY_{n}": "gc.auto", f"GIT_CONFIG_VALUE_{n}": "0"}


def git(repo_dir: Path, *args: str, check: bool = True) -> str:
    r = subprocess.run(["git", "-C", str(repo_dir), *args], capture_output=True, env=git_env(),
                       encoding="utf-8", errors="replace")
    if check and r.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)}: {r.stderr.strip()}")
    return r.stdout


def ensure_clone(repo: str, cache: Path, since: str, filter_: str = "tree:0") -> Path:
    """Partial bare clone. The default, tree:0, is commit-only (no trees, no
    blobs): enough to read history. Pairs diff every PR, so they use blob:none."""
    d = cache / repo.replace("/", "_")
    if not d.exists():
        cache.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["git", "clone", "-q", "--bare", f"--filter={filter_}", f"--shallow-since={since}",
             f"https://github.com/{repo}.git", str(d)],
            check=True,
        )
    return d


def read_log(d: Path, ref: str = "HEAD") -> list[dict]:
    raw = git(d, "log", "-z", "--format=%H%x1f%P%x1f%ae%x1f%B", ref)
    commits = []
    for rec in raw.split("\0"):
        rec = rec.lstrip("\n")
        if not rec:
            continue
        sha, parents, email, body = (rec.split("\x1f", 3) + ["", "", ""])[:4]
        commits.append({"sha": sha, "parents": parents.split(), "email": email, "body": body})
    return commits


def pull_heads(d: Path) -> dict[int, str]:
    out = git(d, "ls-remote", "origin", "refs/pull/*/head")
    heads = {}
    for line in out.splitlines():
        sha, ref = line.split("\t")
        heads[int(ref.split("/")[2])] = sha
    return heads


def merge_base(d: Path, a: str, b: str) -> str | None:
    out = git(d, "merge-base", a, b, check=False).strip()
    return out if SHA_RE.match(out) else None


def find_candidates(d: Path, commits: list[dict]) -> list[dict]:
    """Agent PR merges visible in first-parent history, newest first."""
    cands = []
    for c in commits:
        subject = c["body"].split("\n", 1)[0]
        if len(c["parents"]) == 2:
            m = MERGE_SUBJECT_RE.match(subject)
            if not m:
                continue
            hit = classify_branch(m.group(2))
            signal = "branch:" + m.group(2)
            if not hit:
                side = git(d, "log", "-z", "--format=%ae%x1f%B", "-n", "50",
                           f"{c['parents'][0]}..{c['parents'][1]}", check=False)
                for rec in side.split("\0"):
                    email, _, body = rec.lstrip("\n").partition("\x1f")
                    r = classify_commit(email, body)
                    if r:
                        hit, signal = r
                        break
            if hit:
                cands.append({"kind": "merge", "pr": int(m.group(1)), "merge": c["sha"],
                              "parents": c["parents"], "agent": hit, "signal": signal})
        elif len(c["parents"]) == 1:
            m = SQUASH_SUBJECT_RE.search(subject)
            if not m:
                continue
            r = classify_commit(c["email"], c["body"])
            if r:
                cands.append({"kind": "squash", "pr": int(m.group(1)), "merge": c["sha"],
                              "parents": [c["parents"][0], None], "agent": r[0], "signal": r[1]})
    return cands


def prioritize(cands: list[dict]) -> list[dict]:
    """Real merge commits first (exact parents), then round-robin over agents so
    rare agents are not crowded out; newest first within each group."""
    out = []
    for kind in ("merge", "squash"):
        by_agent: dict[str, list[dict]] = {}
        for c in cands:
            if c["kind"] == kind:
                by_agent.setdefault(c["agent"], []).append(c)
        queues = [by_agent[a] for a in AGENTS if a in by_agent]
        while any(queues):
            for q in queues:
                if q:
                    out.append(q.pop(0))
    return out


# ---------------------------------------------------------------- backports and excludes
#
# A backport recorded as a squash merge pairs the target branch (ours) with a
# PR head that sits on another, far-ahead branch (theirs, e.g. `dev`). The
# squash tree is ours plus a few files, not the merge of ours and theirs, so
# every clean merge of it "differs from the human". Example:
# home-assistant/core#191783 (ours plus 3 files, theirs 5,016 files ahead).

BACKPORT_MIN_SIDE_COMMITS = 50  # cheap pre-filter, commit graph only (no trees)
BACKPORT_MIN_SIDE_FILES = 100
BACKPORT_RATIO = 10


def is_backport(squash_files: int, side_files: int) -> bool:
    """True when the PR side changed far more files since the base than the
    squash commit applied to the target branch.

    squash_files: files changed from ours to the squash commit.
    side_files: files changed from the merge-base to theirs (the PR head).
    A real squash applies (nearly) all of the PR side, so the two are close.
    """
    return side_files >= BACKPORT_MIN_SIDE_FILES and side_files >= BACKPORT_RATIO * max(squash_files, 1)


def changed_files(d: Path, a: str, b: str) -> int | None:
    """Number of paths that differ between commits a and b (None on error)."""
    r = subprocess.run(["git", "-C", str(d), "diff", "--name-only", "--no-renames", a, b],
                       capture_output=True, text=True)
    if r.returncode != 0:
        return None  # e.g. a missing object: unknown, the caller keeps the entry
    return sum(1 for line in r.stdout.splitlines() if line)


def backport_stats(d: Path, ours: str, theirs: str, base: str, merge: str,
                   *, min_commits: int = 0) -> dict | None:
    """Measure both diffs unless the caller skips short histories."""
    try:
        count = git(d, "rev-list", "--count", f"{base}..{theirs}").strip()
    except RuntimeError:
        return None
    if not count.isdigit() or int(count) < min_commits:
        return None
    side = changed_files(d, base, theirs)
    squash = changed_files(d, ours, merge)
    if side is None or squash is None:
        return None
    return dict(side_commits=int(count), side_files=side, squash_files=squash)


def looks_like_backport(d: Path, ours: str, theirs: str, base: str, merge: str) -> bool:
    stats = backport_stats(d, ours, theirs, base, merge, min_commits=BACKPORT_MIN_SIDE_COMMITS)
    return stats is not None and is_backport(stats["squash_files"], stats["side_files"])


def audit_backports(entries: list[dict], cache: Path, since: str,
                    exclude: set[tuple[str, int]], *, clone=ensure_clone) -> list[dict]:
    """Check pinned squash entries, including short histories and known exclusions."""
    groups: dict[str, list[dict]] = {}
    for entry in entries:
        if entry["kind"] == "squash":
            groups.setdefault(entry["repo"], []).append(entry)

    rows = []
    for repo, group in groups.items():
        d = clone(repo, cache, since)

        # Probing a partial clone with cat-file first can trigger a separate
        # lazy fetch per missing SHA. Let fetch negotiate the whole batch.
        shas = [sha for e in group for sha in (e["parents"][1], e["merge"])]
        git(d, "fetch", "-q", "origin", *shas, check=False)
        for e in group:
            ours, theirs = e["parents"]
            if git(d, "cat-file", "-t", theirs, check=False).strip() != "commit":
                git(d, "fetch", "-q", "origin", f"refs/pull/{e['pr']}/head", check=False)
            stats = backport_stats(d, ours, theirs, e["base"], e["merge"])
            if stats is None:
                verdict = "unknown"
                stats = dict(side_commits=None, side_files=None, squash_files=None)
            else:
                side, squash = stats["side_files"], stats["squash_files"]
                if is_backport(squash, side):
                    verdict = "backport"
                elif side >= 50 and side >= 5 * max(1, squash):
                    verdict = "near"
                else:
                    verdict = "ok"
            rows.append(dict(repo=repo, pr=e["pr"], excluded=(repo, e["pr"]) in exclude,
                             verdict=verdict, **stats))
    return rows


def audit_exit_code(rows: list[dict], exclude: set[tuple[str, int]]) -> int:
    return int(any(r["verdict"] == "unknown" or
                   (r["verdict"] == "backport" and (r["repo"], r["pr"]) not in exclude)
                   for r in rows))


def load_excludes(path: Path) -> set[tuple[str, int]]:
    """(repo, pr) pairs from exclude.toml; a missing file excludes nothing."""
    if not path.exists():
        return set()
    with open(path, "rb") as f:
        data = tomllib.load(f)
    out = set()
    for i, x in enumerate(data.get("exclude", [])):
        repo, pr = x.get("repo"), x.get("pr")
        if not isinstance(repo, str) or not isinstance(pr, int) or not x.get("reason"):
            raise ValueError(f"{path}: exclude #{i + 1} needs repo, pr and reason")
        out.add((repo, pr))
    return out


def resolve(repo: str, lang: str, d: Path, cands: list[dict], limit: int,
            exclude: set[tuple[str, int]] = frozenset(), heads: dict[int, str] | None = None) -> list[Entry]:
    """Fill PR heads for squash merges, compute bases, drop trivial merges,
    excluded PRs and backports recorded as squash merges."""
    cands = [c for c in cands if (repo, c["pr"]) not in exclude]
    if heads is None:
        heads = pull_heads(d) if any(c["kind"] == "squash" for c in cands) else {}
    ordered = prioritize(cands)
    shallow_file = d / "shallow"  # bare clone: cut points of the shallow history
    cut = set(shallow_file.read_text().split()) if shallow_file.exists() else set()
    batch = max(2 * limit, 20)
    out = []
    for i, c in enumerate(ordered):
        if len(out) >= limit:
            break
        if i % batch == 0:  # fetch PR heads lazily, a batch at a time
            need = [heads[x["pr"]] for x in ordered[i:i + batch] if x["kind"] == "squash" and x["pr"] in heads]
            if need:
                git(d, "fetch", "-q", "origin", *need, check=False)
        ours, theirs = c["parents"]
        if theirs is None:
            theirs = heads.get(c["pr"])
            if theirs is None or theirs == c["merge"]:
                continue
        if not git(d, "cat-file", "-t", theirs, check=False).strip() == "commit":
            continue
        base = merge_base(d, ours, theirs)
        if base is None or base in (ours, theirs) or base in cut:
            continue  # fast-forward (nothing to merge), or base hidden by the shallow clone
        if c["kind"] == "squash" and looks_like_backport(d, ours, theirs, base, c["merge"]):
            print(f"{repo}#{c['pr']}: dropped, looks like a backport", file=sys.stderr)
            continue
        e = Entry(repo, lang, c["agent"], c["kind"], c["pr"], c["merge"], [ours, theirs], base, c["signal"])
        if not validate_entry(e.__dict__):
            out.append(e)
    return out


# ---------------------------------------------------------------- API mode (by hand)


MAX_WAIT = 120  # longest single sleep for a rate limit, seconds


def api_get(url: str, token: str, retries: int = 5) -> list | dict:  # pragma: no cover - network
    """GET one API url. Sleeps (capped) when rate limited, then retries."""
    req = urllib.request.Request(url, headers={
        "Authorization": f"Bearer {token}",
        "Accept": "application/vnd.github+json",
        "User-Agent": "yonk-bench-collector",
    })
    if "/search/" in url:
        time.sleep(2.2)  # the search API allows 30 requests a minute
    for attempt in range(retries + 1):
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                if r.headers.get("X-RateLimit-Remaining") == "0":
                    reset = int(r.headers.get("X-RateLimit-Reset", "0")) - int(time.time())
                    time.sleep(max(1, min(reset + 1, MAX_WAIT)))
                return json.load(r)
        except urllib.error.HTTPError as e:
            limited = e.headers.get("Retry-After") is not None or e.headers.get("X-RateLimit-Remaining") == "0"
            if e.code in (403, 429) and limited and attempt < retries:  # a plain 403 is access denied: no retry
                wait = e.headers.get("Retry-After")
                if wait is None:
                    reset = int(e.headers.get("X-RateLimit-Reset", "0")) - int(time.time())
                    wait = reset + 1
                print(f"rate limited ({e.code}), sleeping", file=sys.stderr)
                time.sleep(max(5, min(int(wait), MAX_WAIT)))  # at least 5s: secondary limits
                continue
            raise
        except TimeoutError:
            if attempt >= retries:
                raise
    raise RuntimeError("unreachable")


def api_candidates(repo: str, fetch: Callable[[str], list], pages: int) -> list[dict]:
    """Agent PRs from the REST API, in the same shape as find_candidates."""
    cands = []
    for page in range(1, pages + 1):
        prs = fetch(f"https://api.github.com/repos/{repo}/pulls?state=closed&per_page=100&page={page}")
        if not prs:
            break
        for pr in prs:
            cands.append(c) if (c := _api_cand(pr)) else None
    return cands


def _api_cand(pr: dict) -> dict | None:
    if not pr.get("merged_at") or not pr.get("merge_commit_sha"):
        return None
    r = classify_pr(pr)
    if not r:
        return None
    return {"kind": "api", "pr": pr["number"], "merge": pr["merge_commit_sha"],
            "head": pr["head"]["sha"], "agent": r[0], "signal": r[1]}


# Search qualifiers per agent. Search is fuzzy (a title that merely mentions
# the URL matches), so every hit is re-read and re-checked by classify_pr.
SEARCH_QUALIFIERS = {
    "codex": ("author:app/chatgpt-codex-connector", "head:codex", '"chatgpt.com/codex/tasks"'),
    "devin": ("author:app/devin-ai-integration", "head:devin", '"app.devin.ai/sessions"'),
}


def search_agent_prs(repo: str, fetch: Callable[[str], dict | list], agents: Iterable[str],
                     pages: int = 3) -> list[dict]:
    """Merged agent PRs found with targeted issue-search queries, newest first
    within a query; same dict shape as api_candidates. Deduplicated by number."""
    cands: dict[int, dict] = {}
    seen: set[int] = set()
    for agent in agents:
        for qual in SEARCH_QUALIFIERS.get(agent, ()):
            q = urllib.parse.quote(f"repo:{repo} is:pr is:merged {qual}", safe=':"/')
            for page in range(1, pages + 1):
                res = fetch(f"https://api.github.com/search/issues?q={q}&sort=created&order=desc"
                            f"&per_page=100&page={page}")
                items = res.get("items", []) if isinstance(res, dict) else []
                for it in items:
                    n = it["number"]
                    if n in seen:
                        continue
                    seen.add(n)
                    pr = fetch(f"https://api.github.com/repos/{repo}/pulls/{n}")
                    c = _api_cand(pr) if isinstance(pr, dict) else None
                    if c and c["agent"] in agents:
                        cands[n] = c
                if len(items) < 100:
                    break
    return list(cands.values())


def api_to_git_candidates(d: Path, cands: list[dict]) -> list[dict]:
    """Pair each API candidate with its parents. Narrow beats wrong: a one-parent
    commit counts as a squash merge only when its subject ends in `(#<pr>)`;
    otherwise it may be a rebase merge (its parent is the previous rebased
    commit, not the target branch) or have an edited title, and is dropped. A
    two-parent commit must be `Merge pull request #<pr> from ...`."""
    out = []
    for c in cands:
        parents = git(d, "rev-list", "--parents", "-n", "1", c["merge"], check=False).split()[1:]
        if not parents:
            continue
        subject = git(d, "log", "-1", "--format=%s", c["merge"], check=False).strip()
        if len(parents) == 2:
            m = MERGE_SUBJECT_RE.match(subject)
            if m and int(m.group(1)) == c["pr"]:
                out.append({**c, "kind": "merge", "parents": parents})
        elif len(parents) == 1:
            m = SQUASH_SUBJECT_RE.search(subject)
            if m and int(m.group(1)) == c["pr"]:
                out.append({**c, "kind": "squash", "parents": [parents[0], c["head"]]})
    return out


def append_entries(existing: list[dict], new: list[Entry], add_limit: int,
                   exclude: set[tuple[str, int]] = frozenset()) -> list[Entry]:
    """New entries to add after `existing`: both (repo, pr) and (repo, merge)
    must be unseen, excluded PRs stay out, at most add_limit per repo."""
    prs = {(e["repo"], e["pr"]) for e in existing}
    merges = {(e["repo"], e["merge"]) for e in existing}
    added: dict[str, int] = {}
    out = []
    for e in new:
        if (e.repo, e.pr) in prs or (e.repo, e.merge) in merges or (e.repo, e.pr) in exclude:
            continue
        if added.get(e.repo, 0) >= add_limit:
            continue
        added[e.repo] = added.get(e.repo, 0) + 1
        prs.add((e.repo, e.pr))
        merges.add((e.repo, e.merge))
        out.append(e)
    return out


def write_atomic(path: Path, text: str) -> None:
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(text)
    os.replace(tmp, path)


# ---------------------------------------------------------------- pairs
#
# A pair is two agent PRs of one repo that were open at the same time, replayed
# as a merge of one head into the other. Nobody ever made that merge, so a pair
# has no `merge` key and lives under [[pair]], which readers of [[merge]] never
# see. Selection reads only dates, file lists and commit identities; plain git
# counts conflicts afterwards, for the caps. No merge tool runs here.

PAIR_TARGET = 400  # conflicted files the corpus must reach, old entries included
PAIR_REPO_PCT = 15  # one repo's most, percent of PAIR_TARGET
PAIR_STACK_PCT = 5  # one PR stack's most, percent of PAIR_TARGET
PAIR_BASE_GAP = 7 * 86400  # seconds between the two PRs' bases, at most
PAIR_MAX_COMMITS = 100  # a longer PR is an integration or release branch, not one agent's work
PAIRS_PER_PR = 2
PAIRS_PER_REPO = 80
# bench/aggregate.py's CODE_EXTENSIONS
CODE_EXTENSIONS = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".go")
EMPTY_TREE = "4b825dc642cb6eb9a060e54bf8d69288fbee4904"

PAIR_HEADER = """Pairs: two agent PRs of one repo that were open at the same time. Written by
collect.py --pairs. parents = [head of the PR merged first, the other PR's
branch before it took that one in], base = their merge-base, bases = where each
left the target branch. Nobody made this merge, so there is no `merge` key and
no human result: score a pair by parse, `yonk check` and hand review only.
git_conflicts = files plain git leaves conflicted, code_conflicts = the code
files among them, shared_conflicts = those both PRs changed (the rest conflict
with what landed on the target branch between the two bases)."""


@dataclass
class Pair:
    repo: str
    lang: str
    prs: list[int]  # [merged first, merged second]; the lists below follow it
    agents: list[str]
    parents: list[str]
    base: str
    bases: list[str]  # each PR's own base on the target branch; base is the older
    signals: list[str]
    stacks: list[str]
    git_conflicts: int = 0
    code_conflicts: int = 0
    shared_conflicts: int = 0


def dump_pairs(pairs: Iterable[Pair]) -> str:
    out = ["# " + line for line in PAIR_HEADER.splitlines()] + [""]
    for p in pairs:
        out += [
            "[[pair]]",
            f"repo = {_q(p.repo)}",
            f"lang = {_q(p.lang)}",
            'kind = "pair"',
            f"prs = {json.dumps(p.prs)}",
            f"agents = {json.dumps(p.agents)}",
            f"parents = {json.dumps(p.parents)}",
            f"base = {_q(p.base)}",
            f"bases = {json.dumps(p.bases)}",
            f"signals = {json.dumps(p.signals)}",
            f"stacks = {json.dumps(p.stacks)}",
            f"git_conflicts = {p.git_conflicts}",
            f"code_conflicts = {p.code_conflicts}",
            f"shared_conflicts = {p.shared_conflicts}",
            "",
        ]
    return "\n".join(out)


def load_pairs(path: Path) -> list[Pair]:
    if not path.exists():
        return []
    with open(path, "rb") as f:
        raw = tomllib.load(f).get("pair", [])
    return [Pair(**{k: v for k, v in p.items() if k != "kind"}) for p in raw]


def load_seeds(path: Path) -> list[dict]:
    """The [[merge]] entries plain git leaves conflicted (git_conflicts.toml)."""
    if not path.exists():
        return []
    with open(path, "rb") as f:
        return tomllib.load(f).get("merge", [])


def validate_pair(p: dict) -> list[str]:
    """Problems with one raw [[pair]] table (empty list = valid)."""
    errs = []
    if "merge" in p:
        errs.append("a pair has no human merge, so no `merge` key")
    if p.get("kind") != "pair":
        errs.append(f"bad kind {p.get('kind')!r}")
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", str(p.get("repo"))):
        errs.append(f"bad repo {p.get('repo')!r}")
    if p.get("lang") not in LANGS:
        errs.append(f"unknown lang {p.get('lang')!r}")
    ok = {
        "prs": lambda v: isinstance(v, int) and v > 0,
        "agents": lambda v: v in AGENTS,
        "parents": lambda v: isinstance(v, str) and bool(SHA_RE.match(v)),
        "signals": lambda v: isinstance(v, str) and bool(v),
        "stacks": lambda v: isinstance(v, str) and v.startswith(f"{p.get('repo')}#"),
    }
    for key, good in ok.items():
        v = p.get(key)
        if not (isinstance(v, list) and len(v) == 2 and all(good(x) for x in v)):
            errs.append(f"{key} must be two valid values, got {v!r}")
        elif key in ("prs", "parents", "stacks") and v[0] == v[1]:
            errs.append(f"{key} must differ")
    base = p.get("base")
    if not isinstance(base, str) or not SHA_RE.match(base):
        errs.append(f"bad base sha {base!r}")
    elif base in (p.get("parents") or []):
        errs.append("trivial merge: base equals a parent")
    elif not isinstance(p.get("bases"), list) or len(p["bases"]) != 2 or base not in p["bases"]:
        errs.append(f"base must be one of two bases, got {p.get('bases')!r}")
    n = p.get("git_conflicts")
    for key in ("code_conflicts", "shared_conflicts"):
        if not (isinstance(n, int) and isinstance(p.get(key), int) and 0 <= p[key] <= n):
            errs.append(f"bad conflict counts {n!r}, {key} {p.get(key)!r}")
    return errs


def fetch_shas(d: Path, shas: list[str]) -> None:
    """Fetch commits in batches. One sha the server refuses fails its whole
    batch, so halve a failed batch until only the bad sha is left out."""
    for i in range(0, len(shas), 200):
        todo = [shas[i:i + 200]]
        while todo:
            part = todo.pop()
            r = subprocess.run(["git", "-C", str(d), "fetch", "-q", "--no-tags",
                                "--no-write-fetch-head", "origin", *part], capture_output=True, env=git_env())
            if r.returncode and len(part) > 1:
                todo += [part[:len(part) // 2], part[len(part) // 2:]]


def diff_files(d: Path, a: str, b: str) -> set[str]:
    return set(filter(None, git(d, "diff", "--name-only", "-z", "--no-renames", a, b).split("\0")))


def shallow_cut(d: Path) -> set[str]:
    for f in (d / "shallow", d / ".git" / "shallow"):
        if f.exists():
            return set(f.read_text().split())
    return set()


def branch_commits(d: Path, ours: str, head: str) -> dict[str, dict]:
    """The PR's own commits (ours..head) by sha."""
    out = {}
    # -z and \0, never splitlines(): a subject may hold \u2028 and the like.
    for rec in git(d, "log", "-z", "--format=%H%x1f%P%x1f%ae%x1f%at%x1f%s", f"{ours}..{head}").split("\0"):
        if rec:
            sha, parents, email, at, subject = rec.split("\x1f", 4)
            out[sha] = {"parents": parents.split(), "at": int(at), "key": f"{email} {at} {subject}"}
    return out


def branch_states(d: Path, ours: str, head: str, commits: dict[str, dict], dates: dict[str, int],
                  cut: set[str]) -> list[dict]:
    """The PR's branch as it stood at each point its author updated it from the
    target branch, newest first: the head, then the commit before each update
    merge. A rebase leaves no older state behind."""
    tips, at = [head], head
    while at in commits and commits[at]["parents"]:
        merge = len(commits[at]["parents"]) > 1
        at = commits[at]["parents"][0]
        if merge:
            tips.append(at)
    states: list[dict] = []
    for tip in tips:
        todo, seen, authored = [tip], set(), []
        while todo:
            sha = todo.pop()
            if sha not in seen:
                seen.add(sha)
                if sha in commits:
                    todo += commits[sha]["parents"]
                    if len(commits[sha]["parents"]) < 2:
                        authored.append(commits[sha]["at"])
        # Where the branch leaves the target. A single such commit is the
        # merge-base; asking git for each one takes minutes in a large repo.
        bases = [sha for sha in seen if sha not in commits]
        if len(bases) > 1:
            bases = git(d, "merge-base", "--all", ours, tip, check=False).split()
        if len(bases) != 1 or bases[0] == tip or bases[0] in cut or bases[0] not in dates:
            continue
        base = bases[0]
        if states and states[-1]["base"] == base:
            continue  # merged some other branch: the newer state has the same base
        files = diff_files(d, base, tip)
        if authored and files:
            states.append({"head": tip, "base": base, "base_date": dates[base],
                           "start": max(min(authored), dates[base]), "files": sorted(files)})
    return states


def pr_record(d: Path, c: dict, head: str, dates: dict[str, int], cut: set[str]) -> dict | None:
    """What pair selection knows about one merged PR; None = leave it out.
    `dates`: commit dates of the target branch's history."""
    ours = c["parents"][0]
    commits = branch_commits(d, ours, head)
    if len(commits) > PAIR_MAX_COMMITS:
        return None
    states = branch_states(d, ours, head, commits, dates, cut)
    if not states or states[0]["head"] != head:
        return None
    if c["kind"] == "squash":
        # `(#N)` can carry another repo's numbering; then PR N is unrelated.
        if (diff_files(d, ours, c["merge"]).isdisjoint(states[0]["files"])
                or looks_like_backport(d, ours, head, states[0]["base"], c["merge"])):
            return None
    # The shas also find a head that is an ancestor of another PR's head. The
    # author, time and subject survive a rebase, so restacked PRs still join.
    keys = {*commits, *(x["key"] for x in commits.values() if len(x["parents"]) < 2)}
    return {"pr": c["pr"], "agent": c["agent"], "signal": c["signal"], "merge": c["merge"],
            "end": dates[c["merge"]], "states": states, "keys": sorted(keys)}


def pr_records(repo: str, d: Path, since: str, until: str, exclude: set[tuple[str, int]] = frozenset(),
               heads: dict[int, str] | None = None) -> list[dict]:
    """Records of the agent PRs merged from `since` up to, not including, `until` (UTC days)."""
    lo, hi = (int(datetime.fromisoformat(x).replace(tzinfo=timezone.utc).timestamp()) for x in (since, until))
    dates = {}
    for line in git(d, "log", "--format=%H %ct", "HEAD").split("\n"):
        if line:
            sha, ct = line.split()
            dates[sha] = int(ct)
    commits = [c for c in read_log(d) if lo <= dates[c["sha"]] < hi]
    cands: dict[int, dict] = {}
    for c in sorted(find_candidates(d, commits), key=lambda c: (dates[c["merge"]], c["merge"])):
        if (repo, c["pr"]) not in exclude:
            cands.setdefault(c["pr"], c)  # a PR merged twice counts once, the first time
    if heads is None:
        heads = pull_heads(d)
    todo = [(c, c["parents"][1] or heads.get(c["pr"])) for c in cands.values()]
    todo = [(c, h) for c, h in todo if h]
    fetch_shas(d, sorted({h for c, h in todo if c["kind"] == "squash"}))
    cut = shallow_cut(d)

    def one(job: tuple[dict, str]) -> dict | None:
        c, head = job
        try:
            return pr_record(d, c, head, dates, cut)
        except RuntimeError as e:
            print(f"{repo}#{c['pr']}: dropped ({str(e)[-200:]})", file=sys.stderr)
            return None

    with ThreadPoolExecutor(4) as pool:
        return [r for r in pool.map(one, todo) if r]


def stack_ids(repo: str, records: list[dict], seeds: Iterable[dict] = ()) -> dict[int, str]:
    """PR number -> stack label. PRs that share a commit (by sha, or by author
    and author time and subject) are one stack; so are PRs `seeds` lists as one."""
    parent: dict[int, int] = {}

    def find(x: int) -> int:
        parent.setdefault(x, x)
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    owner: dict[str, int] = {}

    def join(key: str, pr: int) -> None:
        a, b = sorted((find(owner.setdefault(key, pr)), find(pr)))
        parent[b] = a  # the smallest PR number is the root, whatever the order

    named = {}
    for s in seeds:
        if s["repo"] == repo:
            join("seed " + s["stack"], s["pr"])
            named[s["pr"]] = s["stack"]
    for r in records:
        for key in r["keys"]:
            join("key " + key, r["pr"])
        find(r["pr"])
    labels: dict[int, str] = {}
    for pr in sorted(named):
        labels.setdefault(find(pr), named[pr])
    return {pr: labels.get(find(pr), f"{repo}#{find(pr)}") for pr in sorted(parent)}


def pair_states(a: dict, b: dict) -> tuple[dict, dict] | None:
    """The two branches as they stood while both PRs were open, or None when the
    rule rejects the pair. `a` merged first, so it is taken at its head; `b` is
    taken at its newest state whose base is older than a's merge. b's final head
    would not do: either it already contains a, or GitHub merged it on top of a
    without a conflict, so such pairs almost never conflict."""
    sa = a["states"][0]
    sb = next((s for s in b["states"] if s["base_date"] < a["end"]), None)
    if (sb is None or sb["start"] >= a["end"] or sa["start"] >= b["end"]
            or abs(sa["base_date"] - sb["base_date"]) > PAIR_BASE_GAP
            or set(sa["files"]).isdisjoint(sb["files"])):
        return None
    return sa, sb


def eligible_pairs(repo: str, lang: str, records: list[dict], stacks: dict[int, str]) -> list[Pair]:
    """Every pair the rule allows, in hash order, each PR in at most
    PAIRS_PER_PR of them. Knows nothing about conflicts."""
    recs = sorted(records, key=lambda r: (r["end"], r["pr"]))
    touched = {r["pr"]: {f for s in r["states"] for f in s["files"]} for r in recs}
    found = []
    for i, a in enumerate(recs):
        for b in recs[i + 1:]:
            if touched[a["pr"]].isdisjoint(touched[b["pr"]]) or stacks[a["pr"]] == stacks[b["pr"]]:
                continue
            got = pair_states(a, b)
            if got:
                low, high = sorted((a["pr"], b["pr"]))
                order = hashlib.sha256(f"{repo}#{low}#{high}".encode()).hexdigest()
                base = min(got, key=lambda s: s["base_date"])["base"]
                found.append((order, a, b, base, got))
    found.sort(key=lambda x: x[0])
    uses: dict[int, int] = {}
    out = []
    for _, a, b, base, states in found:
        if max(uses.get(a["pr"], 0), uses.get(b["pr"], 0)) >= PAIRS_PER_PR:
            continue
        for r in (a, b):
            uses[r["pr"]] = uses.get(r["pr"], 0) + 1
        out.append(Pair(repo, lang, [a["pr"], b["pr"]], [a["agent"], b["agent"]],
                        [s["head"] for s in states], base, [s["base"] for s in states],
                        [a["signal"], b["signal"]], [stacks[a["pr"]], stacks[b["pr"]]]))
    return out


def conflicted_files(d: Path, a: str, b: str, base: str | None = None) -> list[str] | None:
    """Files plain git leaves conflicted when it merges b into a (None = git failed)."""
    # Without --attr-source, git 2.43 reads .gitattributes from a bare clone's
    # HEAD, so the clone's date would decide which merge drivers apply.
    r = subprocess.run(["git", "-C", str(d), f"--attr-source={EMPTY_TREE}", "-c", "core.attributesFile=/dev/null",
                        "merge-tree", "--write-tree", "--name-only", "-z", "--no-messages",
                        *([f"--merge-base={base}"] if base else []), a, b],
                       capture_output=True, env=git_env(), encoding="utf-8", errors="surrogateescape")
    if r.returncode not in (0, 1):
        print(f"merge-tree {a[:12]} {b[:12]}: exit {r.returncode}: {r.stderr.strip()[-200:]}", file=sys.stderr)
        return None
    return [f for f in r.stdout.split("\0")[1:] if f]


def count_conflicts(d: Path, p: Pair, merged: str | None = None) -> Pair | None:
    """Fill the conflict counts. None when the pair is no plain merge of two PRs
    to one branch: the merge-base is not the older of their two bases (they
    target diverged branches, whose own differences would conflict), or the
    later PR already contains the earlier one's merge commit `merged`."""
    a, b = p.parents
    if p.base in (a, b) or git(d, "merge-base", "--all", a, b, check=False).split() != [p.base]:
        return None
    if merged and subprocess.run(["git", "-C", str(d), "merge-base", "--is-ancestor", merged, b],
                                 capture_output=True, env=git_env()).returncode == 0:
        return None
    files = conflicted_files(d, a, b)
    if files is None:
        return None
    shared = diff_files(d, p.bases[0], a) & diff_files(d, p.bases[1], b) if files else set()
    return replace(p, git_conflicts=len(files), code_conflicts=sum(f.endswith(CODE_EXTENSIONS) for f in files),
                   shared_conflicts=len(shared.intersection(files)))


def cap_pairs(pairs: Iterable[Pair], seeds: Iterable[dict], target: int = PAIR_TARGET) -> list[Pair]:
    """Walk one repo's counted pairs in order and skip each one that would take
    the repo or either PR's stack over its cap; that repo's `seeds` count too.
    Zero-conflict pairs stay: they show the conflicts a tool adds. Stops at the
    repo cap or at PAIRS_PER_REPO pairs, and reads a lazy `pairs` no further."""
    repo_cap, stack_cap = target * PAIR_REPO_PCT // 100, target * PAIR_STACK_PCT // 100
    total = 0
    stacks: dict[str, int] = {}
    for s in seeds:
        total += s["git_conflicts"]
        stacks[s["stack"]] = stacks.get(s["stack"], 0) + s["git_conflicts"]
    out: list[Pair] = []
    for p in pairs:
        if total >= repo_cap or len(out) >= PAIRS_PER_REPO:
            break
        n = p.git_conflicts
        if total + n > repo_cap or any(stacks.get(s, 0) + n > stack_cap for s in p.stacks):
            continue
        total += n
        for s in p.stacks:
            stacks[s] = stacks.get(s, 0) + n
        out.append(p)
    return out


def collect_repo_pairs(repo: str, lang: str, cache: Path, since: str, until: str,
                       exclude: set[tuple[str, int]], seeds: list[dict]) -> list[Pair]:
    d = ensure_clone(repo, cache, since, "blob:none")
    records = pr_records(repo, d, since, until, exclude)
    pairs = eligible_pairs(repo, lang, records, stack_ids(repo, records, seeds))
    merged = {r["pr"]: r["merge"] for r in records}

    def counted() -> Iterator[Pair]:
        with ThreadPoolExecutor(4) as pool:
            for i in range(0, len(pairs), 16):
                yield from filter(None, pool.map(lambda p: count_conflicts(d, p, merged[p.prs[0]]),
                                                 pairs[i:i + 16]))

    kept = cap_pairs(counted(), [s for s in seeds if s["repo"] == repo])
    print(f"{repo}: {len(records)} PRs, {len(pairs)} eligible pairs, {len(kept)} kept, "
          f"{sum(p.git_conflicts for p in kept)} conflicted files", file=sys.stderr)
    return kept


def write_corpus(path: Path, merges: Iterable[Entry], pairs: list[Pair]) -> None:
    text = dump_corpus(merges, HEADER)
    write_atomic(path, text + ("\n" + dump_pairs(pairs) if pairs else ""))


def write_pairs(path: Path, pairs: list[Pair], seeds: list[dict], target: int = PAIR_TARGET) -> int:
    """Replace the pairs in `path`. Below `target` conflicted files the caps no
    longer mean 15% and 5%, so write nothing and fail."""
    total = sum(p.git_conflicts for p in pairs) + sum(s["git_conflicts"] for s in seeds)
    if total < target:
        print(f"only {total} conflicted files, need {target}: nothing written. "
              "Move --since earlier or add repos; don't loosen the caps.", file=sys.stderr)
        return 1
    write_corpus(path, [Entry(**e) for e in load_corpus(path)], pairs)
    print(f"wrote {len(pairs)} pairs to {path}, {total} conflicted files in the corpus", file=sys.stderr)
    return 0


def stats(merges: list[dict], pairs: list[Pair], seeds: list[dict]) -> str:
    """The README's count tables."""
    total = sum(p.git_conflicts for p in pairs) + sum(s["git_conflicts"] for s in seeds)
    agent_of = {(m["repo"], m["pr"]): m["agent"] for m in merges}

    def table(name: str, keys: list[str], of_merge: Callable, of_pair: Callable) -> list[str]:
        rows = []
        for k in keys:
            ps = [p for p in pairs if k in of_pair(p)]
            old = sum(s["git_conflicts"] for s in seeds if of_merge(s) == k)
            new = sum(p.git_conflicts for p in ps)
            rows.append((-(old + new), k, sum(of_merge(m) == k for m in merges), old, len(ps),
                         sum(p.git_conflicts > 0 for p in ps), new))
        out = [f"| {name} | Merges | Their conflicted files | Pairs | Pairs that conflict | Their conflicted files "
               "| All conflicted files | Share |", "| --- |" + " --: |" * 7]
        for neg, k, m, old, n, bad, new in sorted(rows):
            out.append(f"| {k} | {m} | {old} | {n} | {bad} | {new} | {-neg} | {-neg / total:.1%} |")
        return out

    repos = sorted({m["repo"] for m in merges} | {p.repo for p in pairs})
    out = table("Repo", repos, lambda x: x["repo"], lambda p: [p.repo])
    out.append(f"| **Total** | {len(merges)} | {sum(s['git_conflicts'] for s in seeds)} | {len(pairs)} "
               f"| {sum(p.git_conflicts > 0 for p in pairs)} | {sum(p.git_conflicts for p in pairs)} | {total} | 100% |")
    out.append("")
    out += table("Agent", list(AGENTS), lambda x: agent_of[x["repo"], x["pr"]], lambda p: p.agents)
    return "\n".join(out)


# ---------------------------------------------------------------- main

HEADER = """Agent-PR benchmark corpus: merges of PRs written by coding agents.
Generated by bench/agent-prs/collect.py; see README.md for the selection rules.
Each [[merge]]: parents = [ours (target branch), theirs (PR side)], base =
their merge-base; the tree of `merge` is the expected result. Fetch the shas
from https://github.com/<repo>.git before a benchmark run."""


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--source", choices=("git", "api"), default="git")
    ap.add_argument("--repos", type=Path, default=HERE / "repos.toml")
    ap.add_argument("--out", type=Path, default=HERE / "corpus.toml")
    ap.add_argument("--cache", type=Path, default=Path(os.environ.get("TMPDIR", "/tmp")) / "yonk-agent-prs")
    ap.add_argument("--since", default="2025-01-01", help="history depth for clones")
    ap.add_argument("--exclude", type=Path, default=HERE / "exclude.toml",
                    help="TOML list of [[exclude]] repo, pr, reason to leave out")
    ap.add_argument("--pages", type=int, default=5, help="API pages of 100 PRs per repo")
    ap.add_argument("--append", action="store_true",
                    help="keep the existing corpus unchanged and add only new entries (api: targeted search)")
    ap.add_argument("--agents", default=",".join(AGENTS),
                    help="comma list; with --append --source api, agents to search for")
    ap.add_argument("--add-limit", type=int, default=10, help="--append: most new entries per repo")
    ap.add_argument("--check-backports", action="store_true",
                    help="audit pinned squash entries in --out without rewriting it")
    ap.add_argument("--pairs", action="store_true",
                    help="replace the [[pair]] entries in --out (git only); [[merge]] entries stay as they are")
    ap.add_argument("--until", default="2026-12-20",
                    help="--pairs: only PRs merged before this UTC day, so a rerun sees the same PRs")
    ap.add_argument("--stats", action="store_true", help="print the README's count tables for --out")
    ap.add_argument("--git-conflicts", type=Path, default=HERE / "git_conflicts.toml",
                    help="the [[merge]] entries plain git leaves conflicted, counted towards the caps")
    args = ap.parse_args(argv)

    if args.stats:
        print(stats(load_corpus(args.out), load_pairs(args.out), load_seeds(args.git_conflicts)))
        return 0

    if args.check_backports:
        exclude = load_excludes(args.exclude)
        rows = audit_backports(load_corpus(args.out), args.cache, args.since, exclude)
        columns = ("repo", "pr", "side_commits", "side_files", "squash_files", "excluded", "verdict")
        print(*columns, sep="\t")
        for row in rows:
            print(*(row[k] for k in columns), sep="\t")
        verdicts = [r["verdict"] for r in rows]
        print(f"{len(rows)} squash entries,", *(f"{v}={verdicts.count(v)}"
              for v in ("backport", "near", "unknown", "ok")), file=sys.stderr)
        return audit_exit_code(rows, exclude)

    with open(args.repos, "rb") as f:
        repos = tomllib.load(f)["repo"]
    if args.pairs:
        exclude, seeds = load_excludes(args.exclude), load_seeds(args.git_conflicts)
        # A failed repo fails the run: skipping it would change the corpus silently.
        with ThreadPoolExecutor(4) as pool:
            got = pool.map(lambda r: collect_repo_pairs(r["name"], r["lang"], args.cache / "blobless", args.since,
                                                        args.until, exclude, seeds), repos)
            return write_pairs(args.out, [p for ps in got for p in ps], seeds)
    token = os.environ.get("GITHUB_TOKEN", "")
    if args.source == "api" and not token:
        print("--source api needs GITHUB_TOKEN", file=sys.stderr)
        return 2

    agents = [a for a in args.agents.split(",") if a]
    bad = [a for a in agents if a not in AGENTS]
    if bad:
        print(f"unknown agents: {bad}", file=sys.stderr)
        return 2
    exclude = load_excludes(args.exclude)
    existing = load_corpus(args.out) if args.append and args.out.exists() else []
    pairs = load_pairs(args.out)  # kept as they are: only --pairs changes them
    entries: list[Entry] = []
    for r in repos:
        name, lang, limit = r["name"], r["lang"], int(r.get("limit", 30))
        try:
            d = ensure_clone(name, args.cache, args.since)
            if args.source == "git":
                cands = find_candidates(d, read_log(d, "HEAD"))
            else:  # pragma: no cover - network
                fetch = lambda u: api_get(u, token)  # noqa: E731
                raw = (search_agent_prs(name, fetch, [a for a in agents if a in SEARCH_QUALIFIERS], args.pages)
                       if args.append else api_candidates(name, fetch, args.pages))
                cands = api_to_git_candidates(d, raw)
            got = resolve(name, lang, d, cands, 10**6 if args.append else limit, exclude)
        except (urllib.error.URLError, TimeoutError, subprocess.CalledProcessError, RuntimeError) as e:
            print(f"{name}: skipped ({e})", file=sys.stderr)
            continue
        if args.append:
            got = [e for e in got if e.agent in agents]
        print(f"{name}: {len(cands)} candidates, {len(got)} kept", file=sys.stderr)
        entries += got
    if args.append:
        new = append_entries(existing, entries, args.add_limit, exclude)
        kept = [Entry(**{k: e[k] for k in ("repo", "lang", "agent", "kind", "pr", "merge", "parents", "base", "signal")})
                for e in existing]
        write_corpus(args.out, kept + new, pairs)
        print(f"appended {len(new)} merges to {args.out} ({len(kept)} kept)", file=sys.stderr)
        return 0
    write_corpus(args.out, entries, pairs)
    print(f"wrote {len(entries)} merges to {args.out}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
