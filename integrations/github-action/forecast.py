#!/usr/bin/env python3
"""Conflict forecast for the Yonk GitHub Action (integrations/github-action).

When a pull request has a merge conflict with its base, this script asks
whether Yonk would have merged it: it runs `git merge-tree` to find the files
Git leaves in conflict, then runs the real `yonk merge` driver on each of
them (base, ours, theirs blobs from the object database). It then posts one
comment on the pull request with the result and a one-line install, or
updates that comment in place on later pushes.

    forecast.py --yonk PATH --base REV --head REV [--pr N] [--no-comment] [--dry-run]

Rules:
- A file counts as resolved only when `yonk merge` exits 0 on it. Anything
  else (yonk conflict, error, binary file, rename, delete, mode or submodule
  conflict) counts as unresolved, so the comment never overclaims.
- No new comment unless Yonk resolves at least one conflicted file. An
  existing forecast comment is always updated, so it never goes stale.
- The forecast is advice: it never fails the job. Problems (no token, a
  read-only token on fork PRs, API errors) become `::warning::` lines.

Standard library only. The GitHub API is called only when posting, with the
token in $GITHUB_TOKEN, against $GITHUB_API_URL / $GITHUB_REPOSITORY.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

MARKER = "<!-- yonk-conflict-forecast -->"
LOGO = (
    '<img src="https://raw.githubusercontent.com/kaiserarg/yonk/main/docs/social/icon.png"'
    ' width="20" height="20" align="top" alt="">'
)
INSTALL = "npm install -g yonk-cli && yonk setup"
REPO_URL = "https://github.com/kaiserarg/yonk"


# ------------------------------------------------------------------ forecast


def git(repo, *args, check=True):
    p = subprocess.run(
        ["git", "-C", repo, *args],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if check and p.returncode != 0:
        raise RuntimeError(
            "git %s failed: %s" % (" ".join(args), p.stderr.decode(errors="replace").strip())
        )
    return p


def parse_merge_tree(out):
    """Parse `git merge-tree --write-tree -z --no-messages` output.

    Returns {path: {stage: (mode, oid)}} for the conflicted files.
    """
    fields = out.split(b"\0")
    conflicts = {}
    # fields[0] is the tree id; conflicted-file entries follow until an
    # empty field (the start of the informational messages, if any).
    for entry in fields[1:]:
        if not entry:
            break
        meta, _, path = entry.partition(b"\t")
        parts = meta.split(b" ")
        if len(parts) != 3 or not path:
            raise ValueError("unexpected git merge-tree entry: %r" % entry)
        mode, oid, stage = (p.decode() for p in parts)
        conflicts.setdefault(path.decode("utf-8", "surrogateescape"), {})[int(stage)] = (
            mode,
            oid,
        )
    return conflicts


def yonk_resolves(repo, yonk, path, stages, tmp):
    """True only when `yonk merge` merges this conflicted path cleanly."""
    ours, theirs = stages.get(2), stages.get(3)
    if ours is None or theirs is None:
        return False  # deleted or renamed on one side: needs a human
    base = stages.get(1)
    regular = ("100644", "100755")
    if ours[0] != theirs[0] or any(s[0] not in regular for s in stages.values()):
        return False  # mode, symlink or submodule conflict
    files = []
    for name, stage in (("base", base), ("ours", ours), ("theirs", theirs)):
        f = os.path.join(tmp, name)
        data = b"" if stage is None else git(repo, "cat-file", "blob", stage[1]).stdout
        with open(f, "wb") as fh:
            fh.write(data)
        files.append(f)
    out = os.path.join(tmp, "merged")
    env = dict(os.environ, YONK_STATS="off")
    p = subprocess.run(
        [yonk, "merge", *files, path, "--output", out],
        cwd=tmp,
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return p.returncode == 0


def forecast(repo, yonk, base, head):
    """Merge `head` into `base` with Git, then try Yonk on each conflict.

    Returns {"conflicted": bool, "resolved": [paths], "unresolved": [paths]}.
    """
    commits = []
    for rev in (base, head):
        if rev.startswith("-"):
            raise ValueError("invalid revision %r" % rev)
        p = git(repo, "rev-parse", "--verify", "--quiet", rev + "^{commit}", check=False)
        if p.returncode != 0:
            raise ValueError("unknown revision %r (fetched? shallow clone?)" % rev)
        commits.append(p.stdout.decode().strip())
    base, head = commits
    p = git(repo, "merge-tree", "--write-tree", "-z", "--no-messages", base, head, check=False)
    if p.returncode == 0:
        return {"conflicted": False, "resolved": [], "unresolved": []}
    if p.returncode != 1:
        raise RuntimeError(
            "git merge-tree failed (needs git 2.38+): %s"
            % p.stderr.decode(errors="replace").strip()
        )
    conflicts = parse_merge_tree(p.stdout)
    if not conflicts:
        raise RuntimeError("git merge-tree reported a conflict but listed no file")
    resolved, unresolved = [], []
    with tempfile.TemporaryDirectory(prefix="yonk-forecast-") as tmp:
        for path in sorted(conflicts):
            ok = False
            try:
                ok = yonk_resolves(repo, yonk, path, conflicts[path], tmp)
            except (OSError, RuntimeError):
                ok = False
            (resolved if ok else unresolved).append(path)
    return {"conflicted": True, "resolved": resolved, "unresolved": unresolved}


# ------------------------------------------------------------------ comment


def _files(paths, limit=20):
    lines = ["- `%s`" % p.replace("`", "'") for p in paths[:limit]]
    if len(paths) > limit:
        lines.append("- ... and %d more" % (len(paths) - limit))
    return "\n".join(lines)


def render(result, base_label="the base branch"):
    """The comment body for a forecast result. Always starts with MARKER."""
    resolved, unresolved = result["resolved"], result["unresolved"]
    total = len(resolved) + len(unresolved)
    install = "Install in one line: `%s` (registers Yonk as this repo's Git merge driver). [What is Yonk?](%s)" % (
        INSTALL,
        REPO_URL,
    )
    if not result["conflicted"]:
        body = (
            "**No merge conflict with %s any more.** Nothing for Yonk to forecast.\n\n%s"
            % (base_label, install)
        )
    elif not unresolved:
        body = (
            "**Yonk would merge this conflict cleanly.**\n\n"
            "Git reports a merge conflict with %s in %d file%s. Yonk merges code "
            "function by function, and resolves %s:\n\n%s\n\n%s"
            % (
                base_label,
                total,
                "" if total == 1 else "s",
                "it" if total == 1 else "all of them",
                _files(resolved),
                install,
            )
        )
    elif resolved:
        body = (
            "**Yonk would resolve %d of the %d conflicted files.**\n\n"
            "Resolved by Yonk's function-by-function merge:\n\n%s\n\n"
            "Still a real conflict (both sides changed the same code):\n\n%s\n\n%s"
            % (len(resolved), total, _files(resolved), _files(unresolved), install)
        )
    else:
        body = (
            "**Yonk would not resolve this conflict either**: both sides changed "
            "the same code in:\n\n%s\n\n%s" % (_files(unresolved), install)
        )
    return "%s\n### %s Yonk conflict forecast\n\n%s\n" % (MARKER, LOGO, body)


def plan(result, existing):
    """Decide what to do: ("create" | "update" | "skip", comment id or None).

    `existing` is the id of the current forecast comment, or None.
    """
    if existing is not None:
        return ("update", existing)
    if result["conflicted"] and result["resolved"]:
        return ("create", None)
    return ("skip", None)


# ------------------------------------------------------------------ GitHub


class GitHub:
    """Minimal GitHub REST client for issue comments (urllib, no deps)."""

    def __init__(self, api_url, repo, token):
        self.api_url = api_url.rstrip("/")
        self.repo = repo
        self.token = token

    def _call(self, method, path, body=None):
        url = path if path.startswith("http") else self.api_url + path
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(url, data=data, method=method)
        req.add_header("Authorization", "Bearer " + self.token)
        req.add_header("Accept", "application/vnd.github+json")
        req.add_header("X-GitHub-Api-Version", "2022-11-28")
        req.add_header("User-Agent", "yonk-check-action")
        if data is not None:
            req.add_header("Content-Type", "application/json")
        with urllib.request.urlopen(req, timeout=30) as resp:
            link = resp.headers.get("Link", "")
            return json.loads(resp.read() or b"null"), link

    def comments(self, pr):
        path = "/repos/%s/issues/%d/comments?per_page=100" % (self.repo, pr)
        while path:
            page, link = self._call("GET", path)
            for c in page or []:
                yield c
            path = _next_link(link)

    def create(self, pr, body):
        self._call("POST", "/repos/%s/issues/%d/comments" % (self.repo, pr), {"body": body})

    def update(self, comment_id, body):
        self._call(
            "PATCH", "/repos/%s/issues/comments/%d" % (self.repo, comment_id), {"body": body}
        )


def _next_link(link):
    for part in link.split(","):
        seg = part.split(";")
        if len(seg) >= 2 and seg[1].strip() == 'rel="next"':
            return seg[0].strip().strip("<>")
    return None


def find_existing(comments):
    """Id of the first comment carrying the forecast marker, or None."""
    for c in comments:
        if MARKER in (c.get("body") or ""):
            return c["id"]
    return None


def publish(api, pr, result, base_label):
    """Create, update or skip the forecast comment. Returns the action taken."""
    existing = find_existing(api.comments(pr))
    action, cid = plan(result, existing)
    body = render(result, base_label)
    if action == "create":
        api.create(pr, body)
    elif action == "update":
        api.update(cid, body)
    return action


# ------------------------------------------------------------------ main


def warn(msg):
    print("::warning title=yonk conflict forecast::%s" % msg.replace("\n", " "))


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--yonk", required=True, help="yonk binary")
    ap.add_argument("--base", required=True)
    ap.add_argument("--head", required=True)
    ap.add_argument("--repo", default=".", help="the repository (default: .)")
    ap.add_argument("--pr", default=os.environ.get("PR_NUMBER", ""))
    ap.add_argument("--base-label", default=os.environ.get("BASE_REF", ""))
    ap.add_argument(
        "--no-comment",
        action="store_true",
        help="opt out of the PR comment: print the forecast to the log only",
    )
    ap.add_argument(
        "--dry-run",
        action="store_true",
        help="print the forecast as JSON instead of commenting",
    )
    args = ap.parse_args(argv)
    label = "`%s`" % args.base_label if args.base_label else "the base branch"

    try:
        result = forecast(args.repo, args.yonk, args.base, args.head)
    except Exception as e:  # advice only: never fail the job
        warn("could not run the forecast: %s" % e)
        return 0

    if args.dry_run:
        out = dict(result, plan=plan(result, None)[0], body=render(result, label))
        print(json.dumps(out, indent=2))
        return 0

    if result["conflicted"]:
        print(
            "yonk conflict forecast: %d of %d conflicted file(s) resolved by Yonk"
            % (len(result["resolved"]), len(result["resolved"]) + len(result["unresolved"]))
        )
    else:
        print("yonk conflict forecast: no merge conflict")

    if args.no_comment:
        print("yonk conflict forecast: conflict-comment is off; no comment")
        return 0
    token = os.environ.get("GITHUB_TOKEN", "")
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    api_url = os.environ.get("GITHUB_API_URL", "https://api.github.com")
    if not args.pr.isdigit():
        print("yonk conflict forecast: not a pull request; no comment")
        return 0
    if not result["conflicted"] and not token:
        return 0
    if not token or not repo:
        warn("no github-token or GITHUB_REPOSITORY; cannot comment")
        return 0
    try:
        action = publish(GitHub(api_url, repo, token), int(args.pr), result, label)
        print("yonk conflict forecast: comment %s" % action)
    except urllib.error.HTTPError as e:
        hint = " (the token needs pull-requests: write; fork PRs get a read-only token)"
        warn("GitHub API returned %d%s" % (e.code, hint if e.code in (403, 404) else ""))
    except Exception as e:
        warn("could not comment: %s" % e)
    return 0


if __name__ == "__main__":
    sys.exit(main())
