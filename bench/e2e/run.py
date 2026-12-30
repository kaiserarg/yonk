#!/usr/bin/env python3
"""End-to-end benchmark (bead yonk-slg.68): time and tokens from merge to a
green build, with plain git and with Yonk as the merge driver.

Per-file merge speed (Yonk 6.6 ms against git's 2.1 ms) measures the wrong
thing. What an agent pays is the whole job: merge, resolve what is left,
build, read the failure if the build is red, fix, build again. This replays
real merge commits and measures that job both ways.

For each repo in a config (default `bench/e2e/repos.toml`), the newest
`scan` two-parent merges of the pinned `head` are merged again, once with
plain git and once with Yonk as the merge driver. A merge where either one
leaves a conflict is a *case*. The human merge commit M is the ground
truth: its build must be green (a red baseline skips the case). Then, for
each mode (`git`, `yonk`):

1. merge: `git merge --no-commit` of the second parent into the first,
   timed (wall clock, `merge_s`). In mode `yonk` the attributes are the
   ones `yonk setup` would write into the first parent's .gitattributes,
   so a line of the repo's own such as `package-lock.json -merge` still
   wins, as it does for a user;
2. resolve: every file left unmerged is resolved with the human's answer
   (M's version). Its token cost is what an agent pays to resolve it by hand,
   the bench/tokens model (`bench/tokens/tokens.mjs`, `resolutionCost`):
   read the conflict hunks with 3 lines of context, then one
   search-and-replace tool call per hunk whose old_string is the hunk with
   its markers and whose new_string is M's text for that hunk. A conflict
   with no markers (modify/delete, binary) costs one `git checkout` command.
   A conflicted lockfile is the exception when the package.json files
   merged to something other than M's (a repo's `deps.relock`): M's
   lockfile locks M's package.json, so the agent regenerates it instead
   (`git checkout --ours -- package-lock.json && npm install
   --package-lock-only`, one command's tokens, its time in time to green;
   if it fails, M's lockfile goes in);
3. build: the repo's `build` commands, timed (`build_s`);
4. a red build means a clean merge was wrong. The agent reads the build
   output (last 60 lines) and `git diff` against M for the files that still
   differ, and writes the fix (one edit per diff hunk); the files are set
   to M's version and the build runs again (`fix_s`).

`time_to_green_s` = merge + builds, with no agent think time (the tokens
stand for that). `tokens` = resolve + read failure + fix. A case is a
*caught break* when git's clean result builds red and Yonk's builds green
(Yonk conflicted on the file git merged wrong, and the human answer went
in). A case where Yonk's build is red and git's is green is a
*Yonk break* (a false clean merge, the worst bug) and is reported first.

The per-case metric lives in `measure_mode` and `case_record`; real-agent
YonkBench (yonk-61c1) can reuse `Mode`/`summarize` with measured tokens in
place of the model.

    python3 -I bench/e2e/run.py [--config FILE] [--only NAME,..] [--work DIR]
        [--yonk PATH] [--out FILE] [--markdown FILE] [--cases N] [--scan N]
    python3 -I bench/e2e/run.py --render bench/e2e/results.json

With `--out`, the results so far are written there (atomically) after
every case, the repo still running marked with an `error` that says the
run stopped before it finished; the final write replaces them. A repo
whose preparation fails on a full disk frees its scratch clones and is
retried once before it fails; one that errors part way (a full disk)
keeps the cases it finished, and if the final write fails, the results
go to stdout instead.

Tokens: with `bench/tokens/node_modules` installed (`npm ci` there) the
counts use o200k_base, as bench/tokens does; otherwise the estimate is
bytes / 4 (yonk's own budget convention). The JSON names which one ran.

TypeScript repos build with `tsc` on installed node_modules. A repo's
`deps` (see `DepsCache`) installs them once per merge, keyed by the bytes
of package.json and the lockfile, and moves the install out of the build
clone and back as builds switch commits; install time is reported apart
(`deps` in the repo's results), not in time to green.

Only cloning, the repos' `setup` commands (go mod download, pip install)
and dependency installs (`deps.install`, on a cache miss) touch the
network; a repo entry with `path` instead of `url` runs
on a local repository, which is how the offline smoke test works. Python
3.11+ standard library only.
"""

from __future__ import annotations

import argparse
import errno
import fnmatch
import hashlib
import json
import os
import re
import shlex
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import tomllib
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
DEFAULT_TIMEOUT = 900
BUILD_TAIL_LINES = 60
CONTEXT = 3
MODES = ("git", "yonk")
DEPS_FAILED = "dependency install failed"
# Yonk's block in .gitattributes (BLOCK_START/BLOCK_END, crates/yonk/src/setup.rs).
ATTRS_START = "# >>> yonk"
ATTRS_END = "# <<< yonk"

# ---------------------------------------------------------------------------
# Token model (pure; unit-tested).


def estimate_tokens(s: str) -> int:
    """yonk's budget convention: 1 token ~ 4 bytes."""
    if not s:
        return 0
    return (len(s.encode("utf-8")) + 3) // 4


class Tokenizer:
    """Counts tokens with o200k_base through node and bench/tokens'
    node_modules when they are installed, else `estimate_tokens`."""

    def __init__(self, force_estimate: bool = False):
        self.name = "bytes/4"
        self._proc: Optional[subprocess.Popen] = None
        mods = ROOT / "bench" / "tokens" / "node_modules" / "js-tiktoken"
        if force_estimate or not mods.is_dir() or not shutil.which("node"):
            return
        script = (
            "const {Tiktoken}=require('js-tiktoken/lite');"
            "const o=require('js-tiktoken/ranks/o200k_base');"
            "const e=new Tiktoken(o.default||o);"
            "const rl=require('readline').createInterface({input:process.stdin});"
            "rl.on('line',l=>{const s=JSON.parse(l);"
            "process.stdout.write(String(s?e.encode(s,'all').length:0)+'\\n')});"
        )
        try:
            self._proc = subprocess.Popen(
                ["node", "-e", script],
                cwd=ROOT / "bench" / "tokens",
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                text=True,
            )
            if self.count("probe") <= 0:
                raise OSError("tokenizer answered 0")
            self.name = "o200k_base"
        except (OSError, ValueError):
            self.close()
            self._proc = None
            self.name = "bytes/4"

    def count(self, s: str) -> int:
        if self._proc is None or self._proc.stdin is None or self._proc.stdout is None:
            return estimate_tokens(s)
        try:
            self._proc.stdin.write(json.dumps(s) + "\n")
            self._proc.stdin.flush()
            return int(self._proc.stdout.readline())
        except (OSError, ValueError) as e:
            raise BenchError(f"the o200k tokenizer (node) stopped: {e}") from e

    def close(self) -> None:
        if self._proc is not None:
            try:
                if self._proc.stdin:
                    self._proc.stdin.close()
                self._proc.wait(timeout=10)
            except (OSError, subprocess.TimeoutExpired):
                self._proc.kill()
            finally:
                if self._proc.stdout:
                    self._proc.stdout.close()


@dataclass
class Block:
    start: int  # line index of `<<<<<<<`
    end: int  # line index of `>>>>>>>`


def conflict_blocks(text: str) -> Tuple[List[str], List[Block]]:
    """The conflict blocks of a file with git (or Yonk) conflict markers, as
    bench/tokens/tokens.mjs `conflictBlocks` finds them."""
    lines = text.split("\n")
    blocks: List[Block] = []
    i = 0
    while i < len(lines):
        if not lines[i].startswith("<<<<<<<"):
            i += 1
            continue
        mid = end = -1
        for j in range(i + 1, len(lines)):
            if lines[j].startswith("=======") and mid < 0:
                mid = j
            elif lines[j].startswith(">>>>>>>") and mid >= 0:
                end = j
                break
        if end < 0:
            break
        blocks.append(Block(i, end))
        i = end + 1
    return lines, blocks


def _find_seq(hay: List[str], needle: List[str], start: int) -> int:
    """Index of the first occurrence of `needle` in `hay` at or after
    `start`, or -1. An empty needle matches at `start`."""
    if not needle:
        return start
    n = len(needle)
    for i in range(start, len(hay) - n + 1):
        if hay[i : i + n] == needle:
            return i
    return -1


def answers_for(lines: List[str], blocks: List[Block], answer: List[str]) -> List[str]:
    """M's text for each conflict block, in order: the lines of `answer`
    between the block's unchanged context above and below (up to 3 lines
    each side, stopping at a neighbouring block). The search walks forward
    through the answer from where the previous block's answer ended, so a
    common context line (a blank line, a `}`) matches next to the block, not
    the first one in the file. Context that is not found falls back to fewer
    lines, then to the answer's rest (above) or end (below)."""
    out: List[str] = []
    cursor = 0
    prev_end = -1
    for k, b in enumerate(blocks):
        next_start = blocks[k + 1].start if k + 1 < len(blocks) else len(lines)
        lo = -1
        for n in range(min(CONTEXT, b.start - prev_end - 1), 0, -1):
            i = _find_seq(answer, lines[b.start - n : b.start], cursor)
            if i >= 0:
                lo = i + n
                break
        if lo < 0:
            lo = cursor
        hi = -1
        for n in range(min(CONTEXT, next_start - b.end - 1), 0, -1):
            i = _find_seq(answer, lines[b.end + 1 : b.end + 1 + n], lo)
            if i >= 0:
                hi = i
                break
        if hi < 0:
            hi = len(answer)
        out.append("\n".join(answer[lo:hi]))
        cursor = hi
        prev_end = b.end
    return out


def resolution_tokens(path: str, conflicted: str, answer: str, count: Callable[[str], int]) -> Dict[str, int]:
    """What an agent pays to resolve one conflicted file to `answer` by hand
    (bench/tokens' model): read the hunks with 3 lines of context, then one
    search-and-replace per hunk."""
    lines, blocks = conflict_blocks(conflicted)
    if not blocks:
        cmd = json.dumps({"command": f"git checkout --theirs -- {shlex.quote(path)}"})
        return {"hunks": 0, "read": 0, "write": count(cmd)}
    hunks = [
        "\n".join(lines[max(0, b.start - CONTEXT) : min(len(lines), b.end + CONTEXT + 1)])
        for b in blocks
    ]
    read = count("\n...\n".join(hunks))
    write = 0
    for b, new in zip(blocks, answers_for(lines, blocks, answer.split("\n"))):
        call = {
            "file_path": path,
            "old_string": "\n".join(lines[b.start : b.end + 1]),
            "new_string": new,
        }
        write += count(json.dumps(call))
    return {"hunks": len(blocks), "read": read, "write": write}


def diff_hunk_count(diff: str) -> int:
    return sum(1 for l in diff.split("\n") if l.startswith("@@"))


def fix_tokens(build_output: str, diff: str, count: Callable[[str], int]) -> Dict[str, int]:
    """What an agent pays after a red build: read the failure (last
    BUILD_TAIL_LINES lines) and the diff against the right answer, then
    write one edit per diff hunk (the edits carry the diff's text, so the
    write is the diff's size)."""
    tail = "\n".join(build_output.rstrip("\n").split("\n")[-BUILD_TAIL_LINES:])
    return {"read": count(tail) + count(diff), "write": count(diff), "hunks": diff_hunk_count(diff)}


# ---------------------------------------------------------------------------
# Records and summaries (pure; unit-tested).


@dataclass
class Mode:
    """One mode's job on one merge: merge, resolve, build (and fix)."""

    conflicted_files: int = 0
    conflict_hunks: int = 0
    merge_s: float = 0.0
    build_s: float = 0.0
    fix_s: float = 0.0
    first_build_green: bool = True
    green: bool = True
    resolve_tokens: int = 0
    fix_tokens: int = 0
    # Files that still differ from M once the conflicts took M's answer: the
    # clean part of the merge chose otherwise than the human (wrong, or an
    # edit the human made in the merge commit itself), whatever the build says.
    differs_from_human: List[str] = field(default_factory=list)
    # Conflicted lockfiles regenerated (`deps.relock`) instead of taking the
    # human's, because the merged manifests differ from the human's; the
    # regeneration's wall time counts in time to green. `relock_failed`:
    # regenerations that failed, after which the human's lockfile went in.
    relocked: List[str] = field(default_factory=list)
    relock_failed: List[str] = field(default_factory=list)
    relock_s: float = 0.0

    @property
    def time_to_green_s(self) -> float:
        return self.merge_s + self.relock_s + self.build_s + self.fix_s

    @property
    def tokens(self) -> int:
        return self.resolve_tokens + self.fix_tokens

    def to_json(self) -> Dict[str, Any]:
        d = asdict(self)
        d["time_to_green_s"] = round(self.time_to_green_s, 3)
        d["tokens"] = self.tokens
        for k in ("merge_s", "relock_s", "build_s", "fix_s"):
            d[k] = round(d[k], 3)
        return d


def case_record(repo: str, commit: str, git: Mode, yonk: Mode, baseline_s: float) -> Dict[str, Any]:
    return {
        "repo": repo,
        "commit": commit[:12],
        "baseline_build_s": round(baseline_s, 3),
        "git": git.to_json(),
        "yonk": yonk.to_json(),
        # Yonk must have conflicted where git merged cleanly: a green build
        # alone could be a flaky one.
        "caught_break": (not git.first_build_green) and yonk.first_build_green and yonk.conflicted_files > 0,
        "yonk_break": (not yonk.first_build_green) and git.first_build_green,
    }


def _median(xs: Sequence[float]) -> Optional[float]:
    return round(statistics.median(xs), 3) if xs else None


def summarize(cases: List[Dict[str, Any]]) -> Dict[str, Any]:
    """Totals and medians over case records, both ways, plus breaks."""
    out: Dict[str, Any] = {"cases": len(cases)}
    for m in MODES:
        ttg = [c[m]["time_to_green_s"] for c in cases]
        tok = [c[m]["tokens"] for c in cases]
        out[m] = {
            "median_time_to_green_s": _median(ttg),
            "total_time_to_green_s": round(sum(ttg), 3),
            "median_tokens": _median(tok),
            "total_tokens": sum(tok),
            "conflicted_files": sum(c[m]["conflicted_files"] for c in cases),
            "conflict_hunks": sum(c[m]["conflict_hunks"] for c in cases),
            "merges_conflicted": sum(1 for c in cases if c[m]["conflicted_files"]),
            "red_first_builds": sum(1 for c in cases if not c[m]["first_build_green"]),
            "never_green": sum(1 for c in cases if not c[m]["green"]),
        }
    out["caught_breaks"] = sum(1 for c in cases if c["caught_break"])
    out["yonk_breaks"] = sum(1 for c in cases if c["yonk_break"])
    g, y = out["git"]["total_tokens"], out["yonk"]["total_tokens"]
    out["tokens_saved_pct"] = round(100.0 * (g - y) / g, 1) if g else None
    gt, yt = out["git"]["total_time_to_green_s"], out["yonk"]["total_time_to_green_s"]
    out["time_saved_pct"] = round(100.0 * (gt - yt) / gt, 1) if gt else None
    return out


def render_markdown(doc: Dict[str, Any]) -> str:
    """The docs/BENCHMARK.md tables for a results document."""
    rows = [("all repos", doc["summary"])] + [(r["name"], r["summary"]) for r in doc["repos"]]
    out = [
        f"Tokens: {doc['tokenizer']}. Cases: merges where git or Yonk left a conflict and the human merge builds green.",
        "",
        "| Repo | Cases | Median time to green, git / Yonk (s) | Total time, git / Yonk (s) | Median tokens, git / Yonk | Total tokens, git / Yonk | Tokens saved | Red first builds, git / Yonk | Caught breaks | Yonk breaks |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]

    def f(x: Any) -> str:
        if x is None:
            return "n/a"
        if isinstance(x, float):
            return f"{x:,.2f}".rstrip("0").rstrip(".") if x % 1 else f"{int(x):,}"
        return f"{x:,}"

    for name, s in rows:
        g, y = s["git"], s["yonk"]
        saved = "n/a" if s["tokens_saved_pct"] is None else f"{s['tokens_saved_pct']}%"
        out.append(
            f"| {name} | {s['cases']} | {f(g['median_time_to_green_s'])} / {f(y['median_time_to_green_s'])}"
            f" | {f(g['total_time_to_green_s'])} / {f(y['total_time_to_green_s'])}"
            f" | {f(g['median_tokens'])} / {f(y['median_tokens'])}"
            f" | {f(g['total_tokens'])} / {f(y['total_tokens'])} | {saved}"
            f" | {g['red_first_builds']} / {y['red_first_builds']} | {s['caught_breaks']} | {s['yonk_breaks']} |"
        )
    errors = [r for r in doc["repos"] if r.get("error")]
    skipped = [r for r in doc["repos"] if r.get("skipped")]
    deps = [r for r in doc["repos"] if r.get("deps")]
    relocks = [(r["name"], relock_counts(r.get("cases", []))) for r in doc["repos"]]
    relocks = [(n, c) for n, c in relocks if any(c.values())]
    if errors or skipped or deps or relocks:
        out.append("")
    for r in errors:
        n = len(r.get("cases", []))
        out.append(f"- {r['name']}: stopped by an error after {n} case{'s' if n != 1 else ''}: {' '.join(str(r['error']).split())}")
    for r in skipped:
        n = sum(r["skipped"].values())
        why = ", ".join(f"{k} {v}" for k, v in sorted(r["skipped"].items()))
        out.append(f"- {r['name']}: {n} merge{'s' if n != 1 else ''} skipped ({why}).")
    for r in deps:
        d = r["deps"]
        n, hits, bad = d["installs"], d["cache_hits"], d["install_failures"]
        out.append(
            f"- {r['name']}: dependencies installed {n} time{'s' if n != 1 else ''} ({f(d['install_s'])} s, not in"
            f" time to green), reused from the cache {hits} time{'s' if hits != 1 else ''}"
            + (f", {bad} install{'s' if bad != 1 else ''} failed" if bad else "")
            + "."
        )
    for name, c in relocks:
        parts = [
            f"{m} {c[m]}" + (f" ({c[m + '_failed']} failed, took the human's)" if c[m + "_failed"] else "")
            for m in MODES
        ]
        out.append(f"- {name}: conflicted lockfiles regenerated against the merged package.json, {', '.join(parts)}.")
    return "\n".join(out) + "\n"


def relock_counts(cases: List[Dict[str, Any]]) -> Dict[str, int]:
    """Lockfiles regenerated (`deps.relock`) per mode, and failed tries.
    Results from before relock existed have neither field."""
    out: Dict[str, int] = {}
    for m in MODES:
        out[m] = sum(len(c[m].get("relocked", [])) for c in cases)
        out[m + "_failed"] = sum(len(c[m].get("relock_failed", [])) for c in cases)
    return out


def combine(docs: List[Dict[str, Any]]) -> Dict[str, Any]:
    """One results document from several runs (say, one per repo): repos
    joined in order, the summary recomputed over all their cases."""
    if not docs:
        raise BenchError("nothing to combine")
    for d in docs:
        if d.get("schema") != "yonk-e2e-bench/1":
            raise BenchError(f"not an e2e results document: schema {d.get('schema')!r}")
    if len({d["tokenizer"] for d in docs}) > 1:
        raise BenchError("the runs used different tokenizers")
    repos = [r for d in docs for r in d["repos"]]
    out = dict(docs[-1])
    out["yonk"] = sorted({d["yonk"] for d in docs})[0] if len({d["yonk"] for d in docs}) == 1 else [d["yonk"] for d in docs]
    out["repos"] = repos
    out["summary"] = summarize([c for r in repos for c in r["cases"]])
    return out


# ---------------------------------------------------------------------------
# Running (git, builds).


class BenchError(Exception):
    def __init__(self, message: str, *, output: str = ""):
        super().__init__(message)
        self.output = output


def git_env() -> Dict[str, str]:
    env = dict(os.environ)
    # Neither the user's global config (a `merge.yonk.driver`, hooks) nor
    # their attributes may leak into either mode.
    env.update(
        GIT_CONFIG_GLOBAL=os.devnull,
        GIT_CONFIG_NOSYSTEM="1",
        GIT_TERMINAL_PROMPT="0",
        YONK_STATS="0",
        GIT_AUTHOR_NAME="yonk-bench",
        GIT_AUTHOR_EMAIL="bench@yonk.invalid",
        GIT_COMMITTER_NAME="yonk-bench",
        GIT_COMMITTER_EMAIL="bench@yonk.invalid",
    )
    for k in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
        env.pop(k, None)
    return env


def git(cwd: Path, *args: str, check: bool = True, env: Optional[Dict[str, str]] = None) -> subprocess.CompletedProcess:
    r = subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, env=env or git_env(), errors="replace"
    )
    if check and r.returncode != 0:
        raise BenchError(f"git {' '.join(args)} in {cwd}: {r.stderr.strip()}", output=r.stderr)
    return r


@dataclass
class RepoCfg:
    name: str
    url: Optional[str]
    path: Optional[str]
    head: str
    build: List[str]
    setup: List[str]
    scan: int
    cases: int
    timeout: int
    env: Dict[str, str]
    deps: Optional["DepsCfg"] = None


@dataclass
class DepsCfg:
    """Installed dependencies (node_modules) cached per merge. `install`
    runs in the build clone when no cached copy matches; `key` globs name
    the files whose content decides whether one matches (package.json and
    the lockfile); `dirs` globs name the directories the install creates;
    `keep` installs stay cached. `relock`, if set, regenerates a conflicted
    lockfile whose package.json merged cleanly (see `RelockCfg`)."""

    install: str
    key: List[str]
    dirs: List[str]
    keep: int = 3
    relock: Optional["RelockCfg"] = None


@dataclass
class RelockCfg:
    """How the agent resolves a conflicted lockfile when the manifests
    (the other `deps.key` files) merged cleanly, or took the human's answer,
    and still differ from the human merge: it does not take the human's
    lockfile, which locks the human's manifests and fails `npm ci` against
    the merged ones; it regenerates it, as `yonk lock fix` says
    (`git checkout --ours -- <lockfile> && <command>`). `lockfile` is the
    lockfile's path in the clone; `command` runs in its directory (network:
    the registry's metadata)."""

    lockfile: str
    command: str


def _str_list(v: Any) -> bool:
    return isinstance(v, list) and bool(v) and all(isinstance(x, str) and x for x in v)


def load_deps(name: str, path: Path, d: Any) -> Optional[DepsCfg]:
    if d is None:
        return None
    if not isinstance(d, dict):
        raise BenchError(f"{path}: repo {name}: `deps` must be a table")
    install = d.get("install")
    if not isinstance(install, str) or not install.strip():
        raise BenchError(f"{path}: repo {name}: `deps.install` must be a command")
    for k in ("key", "dirs"):
        if not _str_list(d.get(k)):
            raise BenchError(f"{path}: repo {name}: `deps.{k}` must be a non-empty list of globs")
        for g in d[k]:
            if os.path.isabs(g) or ".." in Path(g).parts:
                raise BenchError(f"{path}: repo {name}: `deps.{k}` glob {g!r} must stay inside the clone")
    keep = d.get("keep", 3)
    if not isinstance(keep, int) or isinstance(keep, bool) or keep < 1:
        raise BenchError(f"{path}: repo {name}: `deps.keep` must be a positive integer")
    unknown = set(d) - {"install", "key", "dirs", "keep", "relock"}
    if unknown:
        raise BenchError(f"{path}: repo {name}: unknown `deps` keys {sorted(unknown)}")
    relock = load_relock(name, path, d.get("relock"))
    return DepsCfg(install=install, key=list(d["key"]), dirs=list(d["dirs"]), keep=keep, relock=relock)


def load_relock(name: str, path: Path, r: Any) -> Optional[RelockCfg]:
    if r is None:
        return None
    where = f"{path}: repo {name}: `deps.relock`"
    if not isinstance(r, dict):
        raise BenchError(f"{where} must be a table")
    unknown = set(r) - {"lockfile", "command"}
    if unknown:
        raise BenchError(f"{where}: unknown keys {sorted(unknown)}")
    lock, cmd = r.get("lockfile"), r.get("command")
    if not isinstance(lock, str) or not lock or os.path.isabs(lock) or ".." in Path(lock).parts or any(c in lock for c in "*?["):
        raise BenchError(f"{where}.lockfile must be a path inside the clone (no globs)")
    if not isinstance(cmd, str) or not cmd.strip():
        raise BenchError(f"{where}.command must be a command")
    return RelockCfg(lockfile=Path(lock).as_posix(), command=cmd)


def load_config(path: Path) -> List[RepoCfg]:
    try:
        raw = tomllib.loads(path.read_text())
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise BenchError(f"{path}: {e}") from e
    repos = []
    for i, r in enumerate(raw.get("repo", [])):
        if not isinstance(r, dict) or not r.get("name") or not (r.get("url") or r.get("path")):
            raise BenchError(f"{path}: repo[{i}] needs `name` and `url` or `path`")
        build = r.get("build")
        if not isinstance(build, list) or not build or not all(isinstance(c, str) for c in build):
            raise BenchError(f"{path}: repo {r['name']}: `build` must be a non-empty list of commands")
        p = r.get("path")
        if p and not os.path.isabs(p):
            p = str((path.parent / p).resolve())
        repos.append(
            RepoCfg(
                name=r["name"],
                url=r.get("url"),
                path=p,
                head=r.get("head", "HEAD"),
                build=build,
                setup=list(r.get("setup", [])),
                scan=int(r.get("scan", 200)),
                cases=int(r.get("cases", 10)),
                timeout=int(r.get("timeout", DEFAULT_TIMEOUT)),
                env=dict(r.get("env", {})),
                deps=load_deps(r["name"], path, r.get("deps")),
            )
        )
    return repos


def yonk_attributes(yonk: str, before: str = "") -> str:
    """The attribute lines of the block `yonk setup` writes into a
    .gitattributes that holds `before`, read from a run in a scratch
    repository so this stays in step with the binary. The block repeats the
    repo's own driver and `-merge` lines last, so they win."""
    with tempfile.TemporaryDirectory(prefix="yonk-e2e-attr-") as d:
        git(Path(d), "init", "-q")
        attrs = Path(d) / ".gitattributes"
        if before:
            attrs.write_text(before)
        # `yonk setup` refuses without a `yonk` on PATH: give it this one.
        env = git_env()
        with tempfile.TemporaryDirectory(prefix="yonk-e2e-bin-") as bin_dir:
            if os.path.isfile(yonk):
                shutil.copy2(yonk, os.path.join(bin_dir, "yonk" + os.path.splitext(yonk)[1]))
                env["PATH"] = bin_dir + os.pathsep + env.get("PATH", "")
            r = subprocess.run([yonk, "setup", "--no-merge-check"], cwd=d, capture_output=True, text=True, env=env)
        if r.returncode != 0 or not attrs.is_file():
            raise BenchError(f"`yonk setup` failed: {r.stderr.strip()}", output=r.stderr)
        lines = [l.rstrip() for l in attrs.read_text().splitlines()]
    if ATTRS_END not in lines:
        raise BenchError("`yonk setup` wrote no yonk block to .gitattributes")
    end = len(lines) - 1 - lines[::-1].index(ATTRS_END)
    if ATTRS_START not in lines[:end]:
        raise BenchError("`yonk setup` wrote no yonk block to .gitattributes")
    start = end - 1 - lines[:end][::-1].index(ATTRS_START)
    return "".join(l + "\n" for l in lines[start + 1 : end] if l.strip() and not l.lstrip().startswith("#"))


def glob_match(path: str, g: str) -> bool:
    """Whether clone-relative `path` is one `Path.glob(g)` would find: `*`
    stays within one path component, except in a `**` glob."""
    if "**" in g:
        return fnmatch.fnmatchcase(path, g) or (g.startswith("**/") and glob_match(path, g[3:]))
    return fnmatch.fnmatchcase(path, g) and path.count("/") == g.count("/")


def _rm(p: Path) -> None:
    if p.is_symlink() or p.is_file():
        p.unlink()
    elif p.exists():
        shutil.rmtree(p)


class DepsCache:
    """Installed dependencies (node_modules) per merge, for builds that need
    them (`tsc`). Nearly every merge of an npm repo has its own lockfile, so
    one `npm ci` serves the builds of that merge (the human merge's, each
    mode's, the rebuilds after a fix) and any later merge with the same key
    files. The installed directories are moved, not copied: `park` moves them
    from the build clone into `root/<key>/` before the clone switches
    commit, and `restore` moves the entry for the new tree's key back (or
    installs, on a miss). Builds then always run on the dependencies of the
    tree being built, never a stale install. An install that fails is
    remembered for its key and makes every build with that key red.

    Install time is kept out of the build time (`install_s` in `stats`):
    whichever build comes first for a key would pay it, which would favour
    the mode that builds second."""

    def __init__(self, cfg: DepsCfg, root: Path, clone: Path, env: Dict[str, str], timeout: int, log: Callable[[str], None]):
        self.cfg, self.root, self.clone, self.env, self.timeout, self.log = cfg, root, clone, env, timeout, log
        self.current: Optional[str] = None
        self.parks = 0
        self.stats: Dict[str, Any] = {"installs": 0, "cache_hits": 0, "install_failures": 0, "install_s": 0.0}
        root.mkdir(parents=True, exist_ok=True)

    def key(self) -> str:
        """sha256 of the install command and the key files' paths and bytes."""
        h = hashlib.sha256()
        h.update(self.cfg.install.encode() + b"\0")
        for g in self.cfg.key:
            h.update(b"glob\0" + g.encode() + b"\0")
            for f in sorted(p for p in self.clone.glob(g) if p.is_file()):
                h.update(str(f.relative_to(self.clone)).encode() + b"\0")
                h.update(hashlib.sha256(f.read_bytes()).digest())
        return h.hexdigest()[:24]

    def installed_dirs(self) -> List[str]:
        """The clone's directories that `dirs` matches, outermost only."""
        found: List[str] = []
        for g in self.cfg.dirs:
            for p in sorted(self.clone.glob(g)):
                if not p.is_dir() or p.is_symlink():
                    continue
                rel = p.relative_to(self.clone)
                if ".git" in rel.parts or any(Path(f) in (rel, *rel.parents) for f in found):
                    continue
                found.append(str(rel))
        return found

    def park(self) -> None:
        """Move the installed directories out of the clone into the cache."""
        if self.current is None:
            return
        entry = self.root / self.current
        tree = entry / "tree"
        _rm(tree)
        dirs = self.installed_dirs()
        if not dirs:  # nothing to keep (or a build removed it): install again next time
            _rm(entry)
            self.current = None
            return
        for rel in dirs:
            dest = tree / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            os.rename(self.clone / rel, dest)
        (entry / "dirs.json").write_text(json.dumps(dirs))
        self.parks += 1
        (entry / "ok").write_text(f"{time.time_ns()} {self.parks}\n")  # orders eviction
        self.current = None
        self.evict()

    def restore(self) -> Tuple[bool, str]:
        """Put the dependencies of the clone's current tree in place. Returns
        False and the install output when the install fails."""
        if self.current is not None:
            self.park()
        for rel in self.installed_dirs():  # leftovers of an interrupted run
            _rm(self.clone / rel)
        key = self.key()
        entry = self.root / key
        failed = entry / "failed"
        if failed.is_file():
            return False, failed.read_text(errors="replace")
        ok = entry / "ok"
        if ok.is_file():
            ok.unlink()  # the entry is in the clone now, until `park`
            for rel in json.loads((entry / "dirs.json").read_text()):
                dest = self.clone / rel
                dest.parent.mkdir(parents=True, exist_ok=True)
                os.rename(entry / "tree" / rel, dest)
            self.stats["cache_hits"] += 1
            self.current = key
            return True, ""
        _rm(entry)
        entry.mkdir(parents=True)
        self.log(f"  deps {key[:12]}: {self.cfg.install}")
        t = time.perf_counter()
        try:
            r = subprocess.run(
                self.cfg.install, shell=True, cwd=self.clone, env=self.env, capture_output=True,
                text=True, timeout=self.timeout, errors="replace",
            )
            out, code = r.stdout + r.stderr, r.returncode
        except subprocess.TimeoutExpired:
            out, code = f"timeout after {self.timeout}s: {self.cfg.install}", -1
        self.stats["install_s"] = round(self.stats["install_s"] + time.perf_counter() - t, 3)
        if code != 0:
            self.stats["install_failures"] += 1
            for rel in self.installed_dirs():
                _rm(self.clone / rel)
            failed.write_text(f"{DEPS_FAILED}: {self.cfg.install}\n{out}")
            self.evict()
            return False, failed.read_text(errors="replace")
        self.stats["installs"] += 1
        self.current = key
        return True, ""

    def evict(self) -> None:
        """Keep the `keep` most recently used parked installs (and failure
        notes); the one in the clone counts once it is parked."""

        def used(e: Path) -> Tuple[int, int]:
            try:
                a, b = (e / "ok").read_text().split()
                return int(a), int(b)
            except (OSError, ValueError):
                return 0, 0

        parked = sorted(
            (e for e in self.root.iterdir() if e.is_dir() and e.name != self.current and (e / "ok").is_file()),
            key=used,
        )
        for e in parked[: max(0, len(parked) - self.cfg.keep)]:
            _rm(e)
        for e in self.root.iterdir():
            if e.is_dir() and e.name != self.current and not (e / "ok").is_file() and not (e / "failed").is_file():
                _rm(e)  # half-installed or half-parked: an interrupted run


class Runner:
    def __init__(self, cfg: RepoCfg, src: Path, work: Path, yonk: str, tok: Tokenizer, log: Callable[[str], None]):
        self.cfg, self.src, self.work, self.yonk, self.tok, self.log = cfg, src, work, yonk, tok, log
        self.clones: Dict[str, Path] = {}
        self.env = git_env()
        for k, v in cfg.env.items():
            self.env[k] = v.replace("{clone}", str(work / "build"))
        self.deps: Optional[DepsCache] = None
        self.default_attributes = ""
        self.attributes: Dict[str, str] = {}  # .gitattributes text -> Yonk's lines

    def prepare(self) -> None:
        """One scratch clone per mode (shared objects), plus one for builds:
        builds always run in the same directory, so build caches (go's,
        node_modules) are reused and timings compare like with like."""
        for m in (*MODES, "build"):
            d = self.work / m
            if d.exists():
                shutil.rmtree(d)
            git(self.work, "clone", "-q", "--shared", "--no-checkout", str(self.src), str(d))
            git(d, "config", "core.hooksPath", os.devnull)
            git(d, "config", "rerere.enabled", "false")
            self.clones[m] = d
        y = self.clones["yonk"]
        git(y, "config", "merge.yonk.driver", f"{shlex.quote(self.yonk)} merge --marker-size %L %O %A %B %P")
        git(y, "config", "merge.yonk.name", "yonk")
        # info/attributes outranks the repo's own .gitattributes, so `merge`
        # rewrites it for each merge from the first parent's .gitattributes.
        self.default_attributes = yonk_attributes(self.yonk)
        (y / ".git" / "info").mkdir(parents=True, exist_ok=True)
        (y / ".git" / "info" / "attributes").write_text(self.default_attributes)
        b = self.clones["build"]
        if self.cfg.deps is not None:
            self.deps = DepsCache(self.cfg.deps, self.work / "deps", b, self.env, self.cfg.timeout, self.log)
        git(b, "checkout", "-q", "--detach", self.cfg.head)
        for cmd in self.cfg.setup:
            self.log(f"  setup: {cmd}")
            r = subprocess.run(cmd, shell=True, cwd=b, env=self.env, capture_output=True, text=True)
            if r.returncode != 0:
                raise BenchError(f"setup `{cmd}` failed: {r.stderr.strip()[-500:]}", output=r.stderr)

    def candidates(self) -> List[str]:
        r = git(self.src, "rev-list", "--merges", "--max-parents=2", f"--max-count={self.cfg.scan}", self.cfg.head)
        return [l for l in r.stdout.split("\n") if l]

    # -- one mode -----------------------------------------------------------

    def attributes_for(self, commit: str) -> str:
        """Yonk's attribute lines for merging into `commit`^1."""
        r = git(self.clones["yonk"], "cat-file", "blob", f"{commit}^1:.gitattributes", check=False)
        if r.returncode != 0 or not r.stdout:
            return self.default_attributes
        if r.stdout not in self.attributes:
            self.attributes[r.stdout] = yonk_attributes(self.yonk, r.stdout)
        return self.attributes[r.stdout]

    def merge(self, mode: str, commit: str) -> Tuple[float, List[str], bool]:
        """Merge M^2 into M^1 in `mode`'s clone. Returns wall time, the
        unmerged paths, and whether git ran at all (False: an error that is
        not a conflict)."""
        d = self.clones[mode]
        git(d, "reset", "-q", "--hard")
        git(d, "checkout", "-q", "-f", "--detach", f"{commit}^1")
        git(d, "clean", "-qfdx")
        if mode == "yonk":
            (d / ".git" / "info" / "attributes").write_text(self.attributes_for(commit))
        t = time.perf_counter()
        r = git(d, "merge", "--no-commit", "--no-ff", "-q", f"{commit}^2", check=False, env=self.env)
        dt = time.perf_counter() - t
        un = git(d, "diff", "--name-only", "--diff-filter=U", "-z").stdout.split("\0")
        unmerged = sorted(p for p in un if p)
        ok = r.returncode == 0 or bool(unmerged)
        return dt, unmerged, ok

    def resolve(self, mode: str, commit: str, unmerged: List[str], m: Mode) -> None:
        """Resolve every unmerged file to the human's answer, except a
        lockfile whose manifests do not match the human's (`deps.relock`):
        that one is regenerated, as an agent would."""
        d = self.clones[mode]
        relock = self.cfg.deps.relock if self.cfg.deps is not None else None
        lock = relock.lockfile if relock is not None and relock.lockfile in unmerged else None
        costs: Dict[str, Dict[str, int]] = {}
        for p in unmerged:
            f = d / p
            try:
                text = f.read_text() if f.is_file() else ""
            except UnicodeDecodeError:
                text = ""
            ans = git(d, "show", f"{commit}:{p}", check=False)
            costs[p] = resolution_tokens(p, text, ans.stdout if ans.returncode == 0 else "", self.tok.count)
            m.conflict_hunks += costs[p]["hunks"]
        others = [p for p in unmerged if p != lock]
        for p in others:
            m.resolve_tokens += costs[p]["read"] + costs[p]["write"]
        self.take_answer(d, commit, others)
        if lock is None:
            return
        if relock is None:  # unreachable: `lock` is only set with relock
            return
        if self.manifests_match(mode, commit, lock):
            # The human's lockfile locks these very manifests: take it.
            m.resolve_tokens += costs[lock]["read"] + costs[lock]["write"]
            self.take_answer(d, commit, [lock])
            return
        cmd, ok, out, dt = self.relock(d, relock)
        m.relock_s += dt
        m.resolve_tokens += self.tok.count(json.dumps({"command": cmd}))
        if ok:
            m.relocked.append(lock)
            return
        # Regeneration failed (offline, a registry error): the command was
        # paid for, and the human's lockfile goes in at its by-hand cost, as
        # before relock existed.
        last = next((l for l in reversed(out.strip().split("\n")) if l.strip()), "")
        self.log(f"  {commit[:12]} {mode}: relock of {lock} failed, took the human's: {last[:200]}")
        m.relock_failed.append(lock)
        m.resolve_tokens += costs[lock]["read"] + costs[lock]["write"]
        self.take_answer(d, commit, [lock])

    def manifests_match(self, mode: str, commit: str, lock: str) -> bool:
        """Whether the mode clone's `deps.key` files other than `lock` (the
        package.json files) have the human merge's bytes, present or not."""
        assert self.cfg.deps is not None
        d = self.clones[mode]
        globs = self.cfg.deps.key
        here = {p.relative_to(d).as_posix() for g in globs for p in d.glob(g) if p.is_file()}
        ls = git(d, "ls-tree", "-r", "--name-only", "-z", commit).stdout.split("\0")
        in_m = {p for p in ls if p and any(glob_match(p, g) for g in globs)}
        for p in sorted((here | in_m) - {lock}):
            if p not in here or p not in in_m:
                return False
            ans = subprocess.run(["git", "show", f"{commit}:{p}"], cwd=d, capture_output=True, env=git_env())
            if ans.returncode != 0 or ans.stdout != (d / p).read_bytes():
                return False
        return True

    def relock(self, d: Path, relock: "RelockCfg") -> Tuple[str, bool, str, float]:
        """Regenerate `relock.lockfile` in clone `d` from ours' lockfile and
        the merged manifests. Returns the command as the agent types it,
        whether it worked, its output and its wall time."""
        lock = Path(relock.lockfile)
        cwd = d / lock.parent
        cmd = f"git checkout --ours -- {shlex.quote(lock.name)} && {relock.command}"
        if str(lock.parent) not in ("", "."):
            cmd = f"cd {shlex.quote(lock.parent.as_posix())} && {cmd}"
        t = time.perf_counter()
        try:
            r = git(cwd, "checkout", "--ours", "--", lock.name, check=False)
            ok, out = r.returncode == 0, r.stdout + r.stderr
            if ok:
                r = subprocess.run(
                    relock.command, shell=True, cwd=cwd, env=self.env, capture_output=True,
                    text=True, timeout=self.cfg.timeout, errors="replace",
                )
                ok, out = r.returncode == 0, r.stdout + r.stderr
            # A regenerated lockfile that still has markers is no answer.
            if ok and (d / lock).is_file():
                if conflict_blocks((d / lock).read_text(errors="replace"))[1]:
                    ok, out = False, f"{relock.command} left conflict markers in {lock}"
            elif ok:
                ok, out = False, f"{relock.command} wrote no {lock}"
        except subprocess.TimeoutExpired:
            ok, out = False, f"timeout after {self.cfg.timeout}s: {relock.command}"
        except OSError as e:
            ok, out = False, str(e)
        return cmd, ok, out, time.perf_counter() - t

    def take_answer(self, d: Path, commit: str, paths: List[str]) -> None:
        """Set `paths` to M's version (removing the ones M deleted)."""
        in_m = set(git(d, "ls-tree", "-r", "--name-only", "-z", commit, "--", *paths).stdout.split("\0")) if paths else set()
        keep = [p for p in paths if p in in_m]
        gone = [p for p in paths if p not in in_m]
        for i in range(0, len(keep), 200):
            git(d, "checkout", commit, "--", *keep[i : i + 200])
        for p in gone:
            git(d, "rm", "-q", "-f", "--ignore-unmatch", "--", p)

    def differs_from(self, mode: str, commit: str) -> List[str]:
        d = self.clones[mode]
        git(d, "add", "-A")
        out = git(d, "diff", "--cached", "--no-renames", "--name-only", "-z", commit).stdout.split("\0")
        return sorted(p for p in out if p)

    def build(self, tree_of: Optional[str], commit: str) -> Tuple[bool, float, str]:
        """Put the build clone at `commit` with `tree_of`'s working tree (a
        mode clone; None: the commit itself) and run the build commands."""
        b = self.clones["build"]
        if self.deps is not None:
            try:
                self.deps.park()
            except OSError as e:
                raise BenchError(f"dependency cache: {e}") from e
        git(b, "checkout", "-q", "-f", "--detach", commit)
        # Keep ignored files (build caches, venvs), except with cached deps:
        # they are parked, and ignored build output (tsc's emitted .js and
        # .d.ts, .tsbuildinfo) of another commit could turn a build green.
        git(b, "clean", "-qfdx" if self.deps is not None else "-qfd")
        if tree_of is not None:
            src = self.clones[tree_of]
            for p in self.differs_from(tree_of, commit):
                s, t = src / p, b / p
                if s.exists() or s.is_symlink():
                    t.parent.mkdir(parents=True, exist_ok=True)
                    if t.exists() or t.is_symlink():
                        t.unlink() if not t.is_dir() or t.is_symlink() else shutil.rmtree(t)
                    shutil.copy2(s, t, follow_symlinks=False)
                elif t.exists() or t.is_symlink():
                    t.unlink() if not t.is_dir() or t.is_symlink() else shutil.rmtree(t)
        if self.deps is not None:
            try:
                ok, out = self.deps.restore()
            except OSError as e:
                raise BenchError(f"dependency cache: {e}") from e
            if not ok:
                return False, 0.0, out
        t0 = time.perf_counter()
        out: List[str] = []
        ok = True
        for cmd in self.cfg.build:
            cmd = cmd.replace("{yonk}", shlex.quote(self.yonk)).replace("{base}", f"{commit}^1")
            try:
                r = subprocess.run(
                    cmd, shell=True, cwd=b, env=self.env, capture_output=True, text=True,
                    timeout=self.cfg.timeout, errors="replace",
                )
            except subprocess.TimeoutExpired:
                out.append(f"timeout after {self.cfg.timeout}s: {cmd}")
                ok = False
                break
            out.append(r.stdout + r.stderr)
            if r.returncode != 0:
                ok = False
                break
        return ok, time.perf_counter() - t0, "\n".join(out)

    def measure_mode(self, mode: str, commit: str, merge_s: float, unmerged: List[str]) -> Mode:
        m = Mode(conflicted_files=len(unmerged), merge_s=merge_s)
        self.resolve(mode, commit, unmerged, m)
        m.differs_from_human = self.differs_from(mode, commit)
        ok, dt, out = self.build(mode, commit)
        m.build_s, m.first_build_green, m.green = dt, ok, ok
        if not ok:
            d = self.clones[mode]
            diff = git(d, "diff", "--cached", "--no-renames", commit, "-R", "--", *m.differs_from_human).stdout if m.differs_from_human else ""
            cost = fix_tokens(out, diff, self.tok.count)
            m.fix_tokens = cost["read"] + cost["write"]
            self.take_answer(d, commit, m.differs_from_human)
            ok, dt, _ = self.build(mode, commit)
            m.fix_s, m.green = dt, ok
        return m


IN_PROGRESS = "the run stopped before this repo finished (checkpoint)"


def write_atomic(path: Path, text: str) -> None:
    """Write `text` to `path` through a temporary file and a rename, so a
    write that fails part way (a full disk) leaves the previous file whole."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.tmp")
    try:
        tmp.write_text(text)
        os.replace(tmp, path)
    except OSError:
        try:
            tmp.unlink()
        except OSError:
            pass
        raise


def _is_enospc(exc: BaseException) -> bool:
    """Check OS errors (including wrapped ones) and git or setup stderr.
    Command text and paths in the formatted exception can mention ENOSPC."""
    if isinstance(exc, OSError):
        return exc.errno == errno.ENOSPC
    if isinstance(exc, BenchError) and re.search(r"ENOSPC|No space left on device", exc.output, re.IGNORECASE):
        return True
    return isinstance(exc.__cause__, OSError) and _is_enospc(exc.__cause__)


def _at_or_under(path: Path, under: Path) -> bool:
    """Whether `path` is `under` itself or inside it, symlinks resolved."""
    try:
        p, u = path.resolve(), under.resolve()
    except (OSError, RuntimeError) as e:
        raise BenchError(f"cannot verify local source {path} before freeing {under}: {e}") from e
    return p == u or u in p.parents


def _free_repo_work(cfg: RepoCfg, work: Path) -> None:
    """Free this repo's scratch for the retry: `work/w` (the mode and build
    clones, the dependency cache under it) and, for a repo cloned from a
    URL, the source clone `work/src`. A local `cfg.path` is the user's
    repository and never ours to delete; nor is anything outside this
    repo's `work` (sibling repos, the shared --work root, the results
    files): only these two children are touched. A path the failure came
    before is nothing to do; a symlink is unlinked, not followed."""
    doomed = [work / "w"]
    if cfg.path is None:
        doomed.append(work / "src")
    for p in doomed:
        # A --work set inside the user's tree can put the local source
        # under the scratch: freeing that would free their repository.
        if cfg.path is not None and not p.is_symlink() and _at_or_under(Path(cfg.path), p):
            raise BenchError(f"cannot free {p}: it holds the local source {cfg.path}")
        _rm(p)


def _prepare_repo(cfg: RepoCfg, work: Path, yonk: str, tok: Tokenizer, log: Callable[[str], None],
                  fresh: bool) -> Runner:
    """The part of a repo's run before any case, on its own so that a full
    disk can free the scratch and try it once more: the source repository
    (a local `cfg.path`, or a clone under `work`, reused unless `fresh`,
    its head fetched when missing) and `Runner.prepare` (the scratch
    clones, the dependency cache, the setup commands)."""
    work.mkdir(parents=True, exist_ok=True)
    if cfg.path:
        src = Path(cfg.path)
    else:
        src = work / "src"
        if fresh and src.exists():
            shutil.rmtree(src)
        if not src.exists():
            log(f"  cloning {cfg.url}")
            git(work, "clone", "-q", "--no-checkout", cfg.url or "", str(src))
        if git(src, "cat-file", "-e", f"{cfg.head}^{{commit}}", check=False).returncode != 0:
            git(src, "fetch", "-q", "origin", cfg.head)
    run = Runner(cfg, src, work / "w", yonk, tok, log)
    (work / "w").mkdir(exist_ok=True)
    run.prepare()
    return run


def run_repo(cfg: RepoCfg, work: Path, yonk: str, tok: Tokenizer, log: Callable[[str], None], fresh: bool,
             on_case: Optional[Callable[[Dict[str, Any]], None]] = None) -> Dict[str, Any]:
    """Run one repo's cases. `on_case`, if given, gets the repo's record so
    far after each finished case, marked with an `error` of IN_PROGRESS, so
    the caller can checkpoint it.

    A preparation that fails on a full disk (a clone, a fetch, a setup
    command) frees this repo's scratch and is tried once more, everything
    recreated: no case has run yet, so none is lost or run twice. Any other
    error, a cleanup that fails, or a second failure fails the repo as
    before, through main()'s per-repo handler."""
    try:
        run = _prepare_repo(cfg, work, yonk, tok, log, fresh)
    except (BenchError, OSError) as e:
        if not _is_enospc(e):
            raise
        log(f"  {cfg.name}: {e}")
        log(f"  {cfg.name}: freeing the scratch clones under {work} and retrying once")
        try:
            _free_repo_work(cfg, work)
        except (BenchError, OSError) as c:
            raise BenchError(f"{e}; could not free the scratch clones: {c}") from c
        run = _prepare_repo(cfg, work, yonk, tok, log, fresh)
    cases: List[Dict[str, Any]] = []
    skipped: Dict[str, int] = {}

    def skip(why: str) -> None:
        skipped[why] = skipped.get(why, 0) + 1

    error: Optional[str] = None

    def record(err: Optional[str]) -> Dict[str, Any]:
        out = {"name": cfg.name, "head": cfg.head, "build": cfg.build, "cases": list(cases), "skipped": dict(skipped),
               "summary": summarize(cases)}
        if err is not None:
            out["error"] = err
        if run.deps is not None:
            out["deps"] = dict(run.deps.stats)
        return out

    try:
        for commit in run.candidates():
            if len(cases) >= cfg.cases:
                break
            merged = {}
            for mode in MODES:
                merged[mode] = run.merge(mode, commit)
            if not all(ok for _, _, ok in merged.values()):
                skip("merge error")
                continue
            if not merged["git"][1] and not merged["yonk"][1]:
                continue  # clean both ways: not a case
            ok, base_s, out = run.build(None, commit)
            if not ok:
                why = DEPS_FAILED if out.startswith(DEPS_FAILED) else "human merge builds red"
                skip(why)
                last = next((l for l in reversed(out.strip().split("\n")) if l.strip() and "complete log" not in l), "")
                log(f"  {commit[:12]}: {why}, skipped: {last[:200]}")
                continue
            # Alternate which mode builds first, so neither always gets the
            # build cache the other just warmed.
            order = MODES if len(cases) % 2 == 0 else MODES[::-1]
            modes = {mode: run.measure_mode(mode, commit, merged[mode][0], merged[mode][1]) for mode in order}
            rec = case_record(cfg.name, commit, modes["git"], modes["yonk"], base_s)
            cases.append(rec)
            log(
                f"  {commit[:12]}: git {rec['git']['conflicted_files']} conflicted, {rec['git']['tokens']} tok,"
                f" {rec['git']['time_to_green_s']}s; yonk {rec['yonk']['conflicted_files']} conflicted,"
                f" {rec['yonk']['tokens']} tok, {rec['yonk']['time_to_green_s']}s"
                + "".join(f"; {m} relocked {', '.join(rec[m]['relocked'])}" for m in MODES if rec[m]["relocked"])
                + ("; CAUGHT BREAK" if rec["caught_break"] else "")
                + ("; YONK BREAK" if rec["yonk_break"] else "")
            )
            if on_case is not None:
                on_case(record(IN_PROGRESS))
    except (BenchError, OSError) as e:
        # A repo that errors part way (a full disk, a git failure) keeps the
        # cases it finished: hours of builds are not thrown away.
        error = str(e)
        log(f"  {cfg.name}: {error} (keeping {len(cases)} finished case{'s' if len(cases) != 1 else ''})")
    return record(error)


def find_yonk(arg: Optional[str]) -> str:
    cand = arg or os.environ.get("YONK_BIN")
    if not cand:
        builds = [ROOT / "target" / p / "yonk" for p in ("release", "debug")]
        builds = [b for b in builds if b.is_file()]
        if builds:
            cand = str(max(builds, key=lambda b: b.stat().st_mtime))
        else:
            cand = shutil.which("yonk")
    if not cand or not Path(cand).is_file():
        raise BenchError("no yonk binary: pass --yonk, set YONK_BIN or run cargo build")
    return os.path.abspath(cand)


def main(argv: Optional[List[str]] = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--config", type=Path, default=HERE / "repos.toml")
    ap.add_argument("--only", help="comma-separated repo names")
    ap.add_argument("--work", type=Path, default=Path(tempfile.gettempdir()) / "yonk-e2e-bench")
    ap.add_argument("--yonk")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--markdown", type=Path)
    ap.add_argument("--cases", type=int, help="override every repo's `cases`")
    ap.add_argument("--scan", type=int, help="override every repo's `scan`")
    ap.add_argument("--estimate-tokens", action="store_true", help="bytes/4 even when the tokenizer is installed")
    ap.add_argument("--fresh", action="store_true", help="re-clone instead of reusing clones under --work")
    ap.add_argument("--render", type=Path, help="print the markdown table for a results file and exit")
    ap.add_argument("--combine", type=Path, nargs="+", metavar="RUN.json",
                    help="join several results files (one per repo run) into one, written to --out")
    ap.add_argument("-q", "--quiet", action="store_true")
    a = ap.parse_args(argv)

    def log(msg: str) -> None:
        if not a.quiet:
            print(msg, file=sys.stderr, flush=True)

    try:
        if a.render:
            print(render_markdown(json.loads(a.render.read_text())), end="")
            return 0
        if a.combine:
            doc = combine([json.loads(p.read_text()) for p in a.combine])
            text = json.dumps(doc, indent=2) + "\n"
            if a.out:
                a.out.write_text(text)
            else:
                sys.stdout.write(text)
            if a.markdown:
                a.markdown.write_text(render_markdown(doc))
            return 0
        repos = load_config(a.config)
        if a.only:
            want = set(a.only.split(","))
            repos = [r for r in repos if r.name in want]
            if not repos:
                raise BenchError(f"no repo named {a.only} in {a.config}")
        yonk = find_yonk(a.yonk)
        ver = subprocess.run([yonk, "--version"], capture_output=True, text=True).stdout.strip()
        tok = Tokenizer(force_estimate=a.estimate_tokens)
        results: List[Dict[str, Any]] = []
        created = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        yonk_commit = git(ROOT, "describe", "--always", "--dirty", check=False).stdout.strip() or None

        def document(repos_out: List[Dict[str, Any]]) -> Dict[str, Any]:
            return {
                "schema": "yonk-e2e-bench/1",
                "yonk": ver,
                "yonk_commit": yonk_commit,
                "tokenizer": tok.name,
                "created": created,
                "summary": summarize([c for r in repos_out for c in r["cases"]]),
                "repos": repos_out,
            }

        warned = []

        def checkpoint(partial: Dict[str, Any]) -> None:
            # With --out, the results so far go to disk after every case, so
            # a run that is killed or whose disk fills keeps what it finished.
            # A failed checkpoint leaves the previous one whole; the run goes on.
            if not a.out:
                return
            try:
                write_atomic(a.out, json.dumps(document(results + [partial]), indent=2) + "\n")
            except OSError as e:
                if not warned:
                    log(f"  checkpoint to {a.out} failed (the run goes on): {e}")
                    warned.append(e)

        try:
            for cfg in repos:
                if a.cases is not None:
                    cfg.cases = a.cases
                if a.scan is not None:
                    cfg.scan = a.scan
                log(f"{cfg.name}:")
                try:
                    results.append(run_repo(cfg, a.work / re.sub(r"[^A-Za-z0-9._-]", "_", cfg.name), yonk, tok, log, a.fresh,
                                            on_case=checkpoint))
                except (BenchError, OSError) as e:
                    log(f"  {cfg.name}: {e}")
                    results.append({"name": cfg.name, "error": str(e), "cases": [], "skipped": {}, "summary": summarize([])})
        finally:
            tok.close()
        doc = document(results)
        text = json.dumps(doc, indent=2) + "\n"
        lost = False
        if a.out:
            try:
                write_atomic(a.out, text)
            except OSError as e:
                # A full disk must not lose the run: the results go to stdout.
                print(f"bench/e2e: cannot write {a.out} ({e}); the results follow on stdout", file=sys.stderr)
                sys.stdout.write(text)
                lost = True
        else:
            sys.stdout.write(text)
        md = render_markdown(doc)
        if a.markdown:
            try:
                a.markdown.write_text(md)
            except OSError as e:
                print(f"bench/e2e: cannot write {a.markdown}: {e}", file=sys.stderr)
                lost = True
        log(md)
        if doc["summary"]["yonk_breaks"]:
            return 1
        return 2 if lost else 0
    except BenchError as e:
        print(f"bench/e2e: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
