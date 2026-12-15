#!/usr/bin/env python3
"""Collect merges of agent-written pull requests into bench/agent-prs/corpus.toml.

Two sources:

* ``git`` (default, no GitHub API): clone each repo in repos.toml without
  blobs or trees, then find
    - real merge commits ``Merge pull request #N from owner/<agent>/...``
      (branch prefix) or whose merged-in commits carry an agent marker, and
    - squash merges ``... (#N)`` whose message or author carries an agent
      marker; the PR head is read from ``refs/pull/N/head`` with plain git.
* ``api`` (run by hand only, needs GITHUB_TOKEN): list merged PRs through the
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
import tomllib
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


def looks_like_backport(d: Path, ours: str, theirs: str, base: str, merge: str) -> bool:
    """Backport check for one squash entry. Reads trees only when the PR side
    has many commits, so the commit-only clone fetches trees rarely."""
    count = git(d, "rev-list", "--count", f"{base}..{theirs}", check=False).strip()
    if not count.isdigit() or int(count) < BACKPORT_MIN_SIDE_COMMITS:
        return False
    side = changed_files(d, base, theirs)
    squash = changed_files(d, ours, merge)
    if side is None or squash is None:
        return False
    return is_backport(squash, side)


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


def api_get(url: str, token: str) -> list | dict:  # pragma: no cover - network
    req = urllib.request.Request(url, headers={
        "Authorization": f"Bearer {token}",
        "Accept": "application/vnd.github+json",
        "User-Agent": "yonk-bench-collector",
    })
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.load(r)


def api_candidates(repo: str, fetch: Callable[[str], list], pages: int) -> list[dict]:
    """Agent PRs from the REST API, in the same shape as find_candidates."""
    cands = []
    for page in range(1, pages + 1):
        prs = fetch(f"https://api.github.com/repos/{repo}/pulls?state=closed&per_page=100&page={page}")
        if not prs:
            break
        for pr in prs:
            if not pr.get("merged_at") or not pr.get("merge_commit_sha"):
                continue
            r = classify_pr(pr)
            if r:
                cands.append({"kind": "api", "pr": pr["number"], "merge": pr["merge_commit_sha"],
                              "head": pr["head"]["sha"], "agent": r[0], "signal": r[1]})
    return cands


def api_to_git_candidates(d: Path, cands: list[dict]) -> list[dict]:
    out = []
    for c in cands:
        parents = git(d, "rev-list", "--parents", "-n", "1", c["merge"], check=False).split()[1:]
        if len(parents) == 2:
            out.append({**c, "kind": "merge", "parents": parents})
        elif len(parents) == 1:  # squash or rebase merge: pair the target with the PR head
            out.append({**c, "kind": "squash", "parents": [parents[0], c["head"]]})
    return out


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
    args = ap.parse_args(argv)

    with open(args.repos, "rb") as f:
        repos = tomllib.load(f)["repo"]
    token = os.environ.get("GITHUB_TOKEN", "")
    if args.source == "api" and not token:
        print("--source api needs GITHUB_TOKEN", file=sys.stderr)
        return 2

    exclude = load_excludes(args.exclude)
    entries: list[Entry] = []
    for r in repos:
        name, lang, limit = r["name"], r["lang"], int(r.get("limit", 30))
        d = ensure_clone(name, args.cache, args.since)
        if args.source == "git":
            cands = find_candidates(d, read_log(d, "HEAD"))
        else:  # pragma: no cover - network
            cands = api_to_git_candidates(d, api_candidates(name, lambda u: api_get(u, token), args.pages))
        got = resolve(name, lang, d, cands, limit, exclude)
        print(f"{name}: {len(cands)} candidates, {len(got)} kept", file=sys.stderr)
        entries += got
    args.out.write_text(dump_corpus(entries, HEADER))
    print(f"wrote {len(entries)} merges to {args.out}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
