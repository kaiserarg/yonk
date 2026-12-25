#!/usr/bin/env python3
"""History benchmark (bead yonk-z9wn5.4): `yonk verify --history 50` on 10 repos.

For each repo in `repos-history.toml`, fetch the fixed commit and enough of its
history, let yonk replay the last 50 first-parent commits, and save yonk's JSON
document unedited in `history/<owner>__<repo>.json`. No test runs: the numbers
are shares of test files selected, not minutes.

    python3 -I bench/verify/history.py [--only NAME,..] --yonk PATH --work DIR
        [--timeout SECONDS] [--force] [--keep]
    python3 -I bench/verify/history.py --render   # rewrite the table
    python3 -I bench/verify/history.py --check    # exit 1 if the table is stale

One file is saved per repo, as soon as it is done, so an interruption loses one
repo at most. A repo with a saved result is skipped unless --force; a saved
error is tried again. The table is recomputed from the saved commits, and a
document whose own summary disagrees with them stops the render. A repo without
a usable result keeps a row, with the reason.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import time
import tomllib
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
CONFIG = HERE / "repos-history.toml"
DATA = HERE / "history"
PAGE = HERE / "history.md"

BEGIN, END = "<!-- table:begin -->", "<!-- table:end -->"
LANGS = {"ts": "TypeScript", "python": "Python", "go": "Go"}
DEFAULT_TIMEOUT = 45 * 60
INTERRUPT_GRACE = 60

# Variables yonk refuses to run with (GIT_REDIRECTS in verify_cmd/history.rs).
# The other GIT_* variables stay: a proxy may need them.
GIT_REDIRECTS = (
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ATTR_SOURCE",
)

# Type parameters like `class X<in out T>`: see "Limits" in history.md.
VARIANCE = "<(in|out|in out) [A-Z]"

OUTSIDE = "changed paths outside the test map: "
PRELOAD = "changes reach the Bun preload"
SHARED_BY = 3  # repos a kind of reason must appear in for the second table

MANIFESTS = {
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "deno.json",
    "deno.lock",
    "go.mod",
    "go.sum",
    "go.work",
    "go.work.sum",
    "pyproject.toml",
    "setup.cfg",
    "uv.lock",
    "poetry.lock",
    "Pipfile",
    "Pipfile.lock",
    "Cargo.toml",
    "Cargo.lock",
}


class BadData(Exception):
    """A saved document that contradicts itself."""


# ---------------------------------------------------------------------------
# Reading the saved results.


def load_config(path: Path) -> tuple[dict, str]:
    raw = path.read_bytes()
    return tomllib.loads(raw.decode()), hashlib.sha256(raw).hexdigest()


def data_file(data: Path, name: str) -> Path:
    return data / (name.replace("/", "__") + ".json")


def unusable(repo: dict, saved: dict | None, sha: str) -> str | None:
    """Why `saved` gives no numbers for `repo`, or None if it does."""
    if saved is None:
        return "no saved result"
    if saved.get("head") != repo["head"] or saved.get("name") != repo["name"]:
        return "the saved result is of another commit"
    if saved.get("config_sha256") != sha:
        return "the saved result is of another version of repos-history.toml"
    if saved.get("error"):
        return saved["error"]
    commits = (saved.get("result") or {}).get("commits") or []
    if not commits:
        return "the saved result lists no commit"
    if commits[0]["commit"] != repo["head"]:
        return "yonk replayed another commit"
    if all(c["share"] is None for c in commits):
        return "no commit could be replayed with a test file in it"
    return None


def stats(result: dict) -> dict:
    """The numbers of one repo, from its commits. Raises BadData if yonk's own
    summary says otherwise."""
    commits = result["commits"]
    replayed = [c for c in commits if c["error"] is None]
    for c in replayed:
        want = c["selected"] / c["total_tests"] if c["total_tests"] else None
        if (want is None) != (c["share"] is None) or (
            want is not None and abs(want - c["share"]) > 1e-9
        ):
            raise BadData(f"{c['commit']}: share {c['share']}, but its counts give {want}")
    # A commit without a share is unknown, never 0%.
    shares = [c["share"] for c in commits if c["share"] is not None]
    modes = Counter(c["mode"] for c in replayed)
    out = {
        "found": len(commits),
        "replayed": len(replayed),
        "shares": len(shares),
        "median": statistics.median(shares) if shares else None,
        "mean": statistics.fmean(shares) if shares else None,
        "full": modes["full"],
        "none": modes["none"],
        "selected": modes["selected"],
    }
    for ours, theirs in {
        "found": "found",
        "replayed": "replayed",
        "median": "median_share",
        "mean": "mean_share",
        "full": "full_runs",
        "none": "none_runs",
        "selected": "selected_runs",
    }.items():
        a, b = out[ours], result["summary"][theirs]
        if (a is None) != (b is None) or (a is not None and abs(a - b) > 1e-9):
            raise BadData(f"summary.{theirs} is {b}, but the commits give {a}")
    return out


def path_kind(path: str) -> str:
    name = path.rsplit("/", 1)[-1]
    if name in MANIFESTS:
        return name
    if re.fullmatch(r"requirements.*\.txt", name):
        return "requirements*.txt"
    stem, dot, ext = name.rpartition(".")
    return f"*.{ext}" if dot and stem else name


def reason_kinds(reason: str) -> set[str]:
    """The kinds of cause in one full run's reason, each once. yonk names at
    most three paths and counts the rest, so kinds can be missing."""
    if reason.startswith(OUTSIDE):
        paths = re.sub(r" and \d+ more$", "", reason[len(OUTSIDE) :])
        return {f"changed {path_kind(p)}" for p in paths.split(", ")}
    if reason.startswith(PRELOAD):
        return {PRELOAD}
    return {reason}


def full_run_kinds(result: dict) -> Counter:
    """Commits per kind of reason."""
    kinds: Counter = Counter()
    for c in result["commits"]:
        if c["mode"] == "full":
            kinds.update(reason_kinds(c["reason"] or "no reason given"))
    return kinds


# ---------------------------------------------------------------------------
# Rendering.


def order(rows: list[dict]) -> list[dict]:
    """The median repo first, then the others from the smallest share up. With
    an even count it is the larger, less flattering, of the middle two."""
    rows = sorted(rows, key=lambda r: (r["median"], r["mean"], r["name"]))
    mid = len(rows) // 2
    return rows[mid : mid + 1] + rows[:mid] + rows[mid + 1 :]


def code(text: str) -> str:
    """`text` as a code span in a table cell."""
    text = " ".join(text.split())
    fence = "`" * (max((len(run) for run in re.findall("`+", text)), default=0) + 1)
    pad = " " if text.startswith("`") or text.endswith("`") else ""
    return f"{fence}{pad}{text}{pad}{fence}".replace("|", "\\|")


def plural(n: int, noun: str) -> str:
    return f"{n} {noun}" + ("" if n == 1 else "s")


def pct(share: float) -> str:
    return f"{share * 100:.1f}%"


def render(config: Path = CONFIG, data: Path = DATA) -> str:
    """The generated part of history.md."""
    cfg, sha = load_config(config)
    rows, missing, builds, kinds = [], [], set(), {}
    for repo in cfg["repo"]:
        file = data_file(data, repo["name"])
        saved = json.loads(file.read_text()) if file.exists() else None
        why = unusable(repo, saved, sha)
        if why:
            missing.append((repo, why))
            continue
        try:
            row = stats(saved["result"])
        except BadData as e:
            raise BadData(f"{file.name}: {e}") from None
        row |= {"name": repo["name"], "repo": repo, "variance": bool(saved.get("variance"))}
        row["kinds"] = full_run_kinds(saved["result"])
        for kind, n in row["kinds"].items():
            kinds.setdefault(kind, []).append(n)
        builds.add(saved["yonk_commit"])
        rows.append(row)

    n = cfg["commits"]
    out = [
        f"| Repo (commit) | Language | Replayed, of {n} | Median share selected "
        "| Mean share selected | Full runs | Top reason for a full run |",
        "|---|---|---:|---:|---:|---:|---|",
    ]

    def cell(repo: dict) -> str:
        return f"{repo['name']} (`{repo['head'][:10]}`)"

    for i, r in enumerate(order(rows)):
        label = cell(r["repo"])
        if i == 0:
            label = f"**Median repo:** {label}"
        if r["variance"]:
            label += ", not reliable yet"
        top = min(r["kinds"].items(), key=lambda kv: (-kv[1], kv[0]), default=None)
        reason = f"{code(top[0])} ({plural(top[1], 'commit')})" if top else "none"
        replayed = str(r["replayed"])
        if r["shares"] < r["replayed"]:
            replayed += f" ({r['shares']} with tests)"
        out.append(
            f"| {label} | {LANGS[r['repo']['lang']]} | {replayed} | {pct(r['median'])} "
            f"| {pct(r['mean'])} | {r['full']} | {reason} |"
        )
    for repo, why in missing:
        why = " ".join(why.split()).replace("|", "\\|")
        out.append(f"| {cell(repo)} | {LANGS[repo['lang']]} | no result: {why} | | | | |")

    out += ["", f"Reasons for full runs found in {SHARED_BY} or more repos:", ""]
    shared = [(k, len(v), sum(v)) for k, v in kinds.items() if len(v) >= SHARED_BY]
    if shared:
        out += ["| Reason | Repos, at least | Commits, at least |", "|---|---:|---:|"]
        for kind, repos, commits in sorted(shared, key=lambda s: (-s[1], -s[2], s[0])):
            out.append(f"| {code(kind)} | {repos} | {commits} |")
    else:
        out.append("None.")
    if builds:
        out += ["", "Yonk's source was last changed in " + ", ".join(f"`{b[:10]}`" for b in sorted(builds)) + "."]
    return "\n".join(out)


def replace_block(page: str, block: str) -> str:
    if page.count(BEGIN) != 1 or page.count(END) != 1 or page.index(BEGIN) > page.index(END):
        raise ValueError(f"the page needs one {BEGIN} followed by one {END}")
    head, rest = page.split(BEGIN)
    return f"{head}{BEGIN}\n{block}\n{END}{rest.split(END)[1]}"


# ---------------------------------------------------------------------------
# Running.


def git(cwd: Path, *args: str) -> str:
    p = subprocess.run(["git", *args], cwd=cwd, env=clean_env(), capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(f"git {args[0]}: {p.stderr.strip()}")
    return p.stdout


def clean_env(**extra: str) -> dict:
    env = {k: v for k, v in os.environ.items() if k not in GIT_REDIRECTS}
    return env | {"GIT_TERMINAL_PROMPT": "0"} | extra


def yonk_source(root: Path = ROOT) -> str:
    """The commit that last changed yonk's source. Refuses edited source: the
    saved commit would not describe the binary."""
    paths = ("crates", "Cargo.toml", "Cargo.lock")
    if git(root, "status", "--porcelain", "--", *paths).strip():
        sys.exit("yonk's source has uncommitted changes: commit them and rebuild first")
    return git(root, "log", "-1", "--format=%H", "--", *paths).strip()


def clone(repo: dict, commits: int, dest: Path) -> None:
    url = repo.get("url", f"https://github.com/{repo['name']}")
    dest.mkdir(parents=True)
    git(dest, "init", "--quiet")
    # No --filter: yonk turns lazy fetches off, so every blob must be here.
    # One commit more than the parents needed.
    git(dest, "fetch", "--quiet", "--no-tags", "--depth", str(commits + 2), url, repo["head"])
    git(dest, "checkout", "--quiet", "--detach", "FETCH_HEAD")
    head = git(dest, "rev-parse", "HEAD").strip()
    if head != repo["head"]:
        raise RuntimeError(f"fetched {head}, not {repo['head']}")


def variance_places(repo: dict, dest: Path) -> list[str]:
    """`path:line` of each type parameter list yonk may not parse."""
    if repo["lang"] != "ts":
        return []
    cmd = ["git", "grep", "-nE", VARIANCE, "--", "*.ts", "*.tsx"]
    p = subprocess.run(cmd, cwd=dest, env=clean_env(), capture_output=True, text=True, errors="replace")
    if p.returncode > 1:
        raise RuntimeError(f"git grep: {p.stderr.strip()}")
    return [":".join(line.split(":", 2)[:2]) for line in p.stdout.splitlines()]


def replay(yonk: Path, dest: Path, commits: int, tmp: Path, timeout: float) -> dict:
    tmp.mkdir(parents=True, exist_ok=True)
    proc = subprocess.Popen(
        [str(yonk), "verify", "--history", str(commits), "--json"],
        cwd=dest,
        env=clean_env(TMPDIR=str(tmp)),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        start_new_session=True,
    )
    try:
        out, err = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        # SIGINT lets yonk remove its worktree.
        proc.send_signal(signal.SIGINT)
        try:
            proc.communicate(timeout=INTERRUPT_GRACE)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.communicate()
        raise RuntimeError(f"timed out after {timeout / 60:g} minutes") from None
    except BaseException:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.communicate()
        raise
    if proc.returncode != 0:
        raise RuntimeError(f"yonk exited with {proc.returncode}: {err.strip()[-500:]}")
    return json.loads(out)


def save(path: Path, doc: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(doc, indent=2) + "\n")
    os.replace(tmp, path)


def error_line(e: Exception, work: Path) -> str:
    text = str(e) or type(e).__name__
    for path, name in ((work, "<work>"), (ROOT, "<yonk>"), (Path.home(), "<home>")):
        text = text.replace(str(path), name)
    return " ".join(text.split())


def run_repo(repo: dict, commits: int, sha: str, args, yonk_commit: str, version: str) -> dict:
    doc = {
        "name": repo["name"],
        "head": repo["head"],
        "config_sha256": sha,
        "yonk_version": version,
        "yonk_commit": yonk_commit,
    }
    place = args.work / repo["name"].replace("/", "__")
    shutil.rmtree(place, ignore_errors=True)
    start = None
    try:
        clone(repo, commits, place / "clone")
        doc["variance"] = variance_places(repo, place / "clone")
        start = time.monotonic()
        result = replay(args.yonk, place / "clone", commits, place / "tmp", args.timeout)
        outcome = {"result": result}
    except Exception as e:  # one repo's failure must not lose the others
        outcome = {"error": error_line(e, args.work)}
    doc["seconds"] = round(time.monotonic() - start, 1) if start is not None else None
    if not args.keep:
        shutil.rmtree(place, ignore_errors=True)
    return doc | outcome


def run(args) -> int:
    cfg, sha = load_config(args.config)
    only = {n for n in args.only.split(",") if n}
    unknown = only - {r["name"] for r in cfg["repo"]}
    if unknown:
        sys.exit(f"not in {args.config.name}: {', '.join(sorted(unknown))}")
    yonk_commit = yonk_source()
    args.yonk, args.work = args.yonk.resolve(), args.work.resolve()
    version = subprocess.run(
        [str(args.yonk), "--version"], capture_output=True, text=True, check=True
    ).stdout.strip()
    failed = 0
    for repo in cfg["repo"]:
        if only and repo["name"] not in only:
            continue
        file = data_file(args.data, repo["name"])
        if file.exists() and not args.force:
            saved = json.loads(file.read_text())
            fresh = saved.get("head") == repo["head"] and saved.get("config_sha256") == sha
            if fresh and "result" in saved:
                print(f"{repo['name']}: already saved", file=sys.stderr)
                continue
        print(f"{repo['name']}: running", file=sys.stderr, flush=True)
        doc = run_repo(repo, cfg["commits"], sha, args, yonk_commit, version)
        save(file, doc)
        failed += "error" in doc
        print(f"{repo['name']}: {doc.get('error', 'saved')}", file=sys.stderr, flush=True)
    return 1 if failed else 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--config", type=Path, default=CONFIG)
    ap.add_argument("--data", type=Path, default=DATA)
    ap.add_argument("--page", type=Path, default=PAGE)
    ap.add_argument("--only", default="", help="comma-separated repo names")
    ap.add_argument("--yonk", type=Path, default=ROOT / "target/release/yonk")
    ap.add_argument("--work", type=Path, help="folder for the clones, deleted after each repo")
    ap.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT, help="seconds per repo")
    ap.add_argument("--force", action="store_true", help="run repos that have a saved result")
    ap.add_argument("--keep", action="store_true", help="keep the clones")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--render", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = ap.parse_args(argv)
    if not (args.render or args.check):
        if args.work is None:
            ap.error("--work is needed to run")
        return run(args)
    page = args.page.read_text()
    new = replace_block(page, render(args.config, args.data))
    if args.render:
        args.page.write_text(new)
    elif new != page:
        print(f"{args.page.name} is stale: run history.py --render", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
