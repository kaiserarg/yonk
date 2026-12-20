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

The benchmark never runs this script: it reads corpus.toml offline.
Python 3.11+ standard library only.
"""

from __future__ import annotations

import argparse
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
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Iterable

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


def git(repo_dir: Path, *args: str, check: bool = True) -> str:
    r = subprocess.run(["git", "-C", str(repo_dir), *args], capture_output=True, text=True)
    if check and r.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)}: {r.stderr.strip()}")
    return r.stdout


def ensure_clone(repo: str, cache: Path, since: str) -> Path:
    """Commit-only (no trees, no blobs) bare clone, enough to read history."""
    d = cache / repo.replace("/", "_")
    if not d.exists():
        cache.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["git", "clone", "-q", "--bare", "--filter=tree:0", f"--shallow-since={since}",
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
    args = ap.parse_args(argv)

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
        write_atomic(args.out, dump_corpus(kept + new, HEADER))
        print(f"appended {len(new)} merges to {args.out} ({len(kept)} kept)", file=sys.stderr)
        return 0
    write_atomic(args.out, dump_corpus(entries, HEADER))
    print(f"wrote {len(entries)} merges to {args.out}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
