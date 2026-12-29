#!/usr/bin/env python3
"""YonkBench: do parallel coding agents finish more tasks with Yonk than with plain git?

Method: docs/YONKBENCH.md. Bead yonk-dff.8; the task set in taskset/ is bead yonk-egv.

For every task pair (bench/yonkbench/tasks/<id>/pair.json) and every mode (`git`,
`yonk`) the runner:

0. for a pinned repo task, first runs its check once on the pinned commit
   (bead yonk-l166). A check that fails there before any agent works would
   count against both modes as a broken final check, so the pair is skipped
   and reported instead (`--no-baseline` turns this off; the `baseline`
   command runs only these checks),
1. builds a fresh repository from the pair's base (in `yonk` mode it first runs
   `yonk init`, plus `--agent --harness <h>` for a real agent, and commits what
   it installs),
2. gives every agent of the pair its own git worktree and branch,
3. runs the agents in parallel,
4. merges each branch into `main` as soon as its agent finishes (a merge queue
   in finish order). A conflicted merge is aborted, counted, and handed back to
   the agent as a retry (a real agent gets the conflict markers to resolve; a
   fake agent redoes its scripted edit on the new `main`). A merge that fails
   with no unmerged files (a hook, or any other git error) is no conflict: it
   is aborted and recorded as a merge error, with git's message, and the task
   is not retried,
5. runs the pair's check on `main` after every landed merge, so a clean merge
   that breaks the build or tests is recorded, not hidden, and, when a yonk
   binary is available, `yonk check` on the merge commit (in both modes), so
   the report shows how many landed merges and broken merges it flags. A check
   that never ran to a verdict -- timed out, killed, or could not start -- fails a
   scripted episode with its output instead of counting as a break (bead
   yonk-hvg0). Merges run with `--no-verify`: the pre-merge-commit gate `yonk
   init` installs would otherwise stop a flagged merge, which the queue would
   miscount as a conflict,
6. with `--score-gate`, in `yonk` mode only, first tries each clean merge with
   the hooks on, so the merge-check gate `yonk init` installs (the
   pre-merge-commit hook) runs as it would for a real agent. A merge it stops
   is counted as blocked (`merges_blocked`, and `broken_merges_blocked` when
   the pair's check then fails on it), aborted, and landed with `--no-verify`
   as in step 5, so every other metric is the same as without the flag,
7. with `--headsup on` (yonk mode; bead yonk-dff.28.7), lets heads-up notes reach the
   agents: a real agent gets them through the hooks `yonk init --agent` installs, and
   for the mock agent the harness plays those hooks (`yonk headsup scan` in the agent's
   worktree, then `yonk headsup` to read its notes) before each merge; a mock agent
   that gets a note replays its `headsup_edits` to adapt. `--headsup off` (the
   default) takes the heads-up hooks out and delivers nothing. `off,on` runs both;
   `report` shows heads-up-on episodes as their own `yonk+headsup` row. The
   interface-change pairs in interface/ measure it,
8. writes one JSON line per (pair, mode) episode to the results file.

`report` turns results files into the markdown tables of docs/YONKBENCH.md.

Agents:
- `auto` (the default): `claude` when ANTHROPIC_API_KEY is set, else `codex` when
  OPENAI_API_KEY is set, else `mock`. So with no keys the run is the mock run.
- `mock` (also `fake`, `--dry-run`): a scripted mock agent that replays the canned
  edits shipped with each pair (`edits` in pair.json, or a `fake` shell script).
  Offline, no API keys, deterministic; token counts are estimates. This checks
  the harness and the task set; it is not a result.
- `claude`, `codex`: real headless agents. They need model API keys, cost money,
  and must never run in CI. The command templates live in AGENT_TEMPLATES and can
  be replaced with `--agent-cmd`.

Python 3.9+ standard library only.
"""
from __future__ import annotations

import argparse
import concurrent.futures as cf
import json
import os
import re
import shlex
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Callable, Dict, List, NamedTuple, Optional, Tuple

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parent.parent
DEFAULT_TASKS = HERE / "tasks"  # the harness self-test pairs
TASKSET = HERE / "taskset"  # the task set for a published result (docs/YONKBENCH.md)
# Interface-change pairs for the heads-up on/off comparison (bead yonk-dff.28.7).
INTERFACE = HERE / "interface"
KINDS = ("cooperbench", "repo")
# What a pair is built to show; `report` and the taskset tests group by it.
CATEGORIES = ("false-conflict", "same-entity", "true-conflict", "semantic-break", "independent")
MODES = ("git", "yonk")
# `run --headsup`: in yonk mode, whether heads-up notes reach the agents (on) or not (off).
HEADSUP = ("off", "on")
# What `report` and `expect` group episodes by: the mode, and yonk mode with heads-up on.
HEADSUP_VARIANT = "yonk+headsup"
VARIANTS = (*MODES, HEADSUP_VARIANT)
SCHEMA = 1

# The scripted mock agent replays canned edits. `fake` is its older name.
SCRIPTED = ("mock", "fake")
# `--agent auto`: the first agent whose API key is set, else the mock agent.
KEY_AGENTS = (("ANTHROPIC_API_KEY", "claude"), ("OPENAI_API_KEY", "codex"))
# Metrics a pair's `expect` may pin per mode (checked by the mock-run test).
EXPECT_KEYS = ("tasks_merged", "conflicts", "retries", "broken_merges", "final_check_passed",
               "headsup_notes_delivered", "headsup_self_notes")

# Headless agent commands. `{prompt}` is replaced by the task prompt (one argv
# element, never through a shell). The agent runs with its worktree as cwd.
AGENT_TEMPLATES: Dict[str, Dict[str, Any]] = {
    "claude": {
        "cmd": ["claude", "-p", "{prompt}", "--output-format", "json", "--permission-mode", "acceptEdits"],
        "harness": "claude-code",
    },
    "codex": {
        "cmd": ["codex", "exec", "--json", "--full-auto", "{prompt}"],
        "harness": "codex",
    },
}

PREAMBLE = (
    "You are one of several agents working in parallel on this repository, each in "
    "its own git worktree. Do only the task below. Leave your changes in the working "
    "tree; the harness commits and merges them.\n\nTask: "
)
RESOLVE_PROMPT = (
    "Your branch could not be merged into main because another agent's work landed "
    "first and the merge conflicted. Main has been merged into your worktree and the "
    "conflicted files contain conflict markers: {files}. Resolve every conflict so that "
    "both your task and the other work are kept, and make sure the code still works. "
    "Leave the result in the working tree.\n\nYour original task: {prompt}"
)


# What a mock agent is taken to read when a heads-up note reaches it (token estimate only).
HEADSUP_PROMPT = (
    "Heads-up from Yonk: another agent changed code yours uses. Adapt your work to it.\n{notes}\n\n"
    "Your task: {prompt}"
)


class BenchError(Exception):
    """A task pair or the environment is unusable; reported, never a traceback."""


# --------------------------------------------------------------------------- pairs


@dataclass
class AgentSpec:
    id: str
    prompt: str
    fake: Optional[str] = None
    fake_delay: float = 0.0
    # Canned edits the mock agent replays (see apply_edits); used instead of `fake`.
    edits: Optional[List[Dict[str, Any]]] = None
    # Canned edits the mock agent replays when it receives a heads-up note (`run --headsup on`):
    # how it adapts its own code to the other agent's change.
    headsup_edits: Optional[List[Dict[str, Any]]] = None

    @property
    def scripted(self) -> bool:
        return self.fake is not None or self.edits is not None


@dataclass
class Pair:
    id: str
    dir: Path
    kind: str
    language: str
    source: str
    check: Optional[str]
    agents: List[AgentSpec]
    base: Optional[Path] = None
    repo: Optional[Dict[str, str]] = None
    # Expected mock-run outcome per mode: {"git": {"tasks_merged": 2, ...}, "yonk": {...}}.
    expect: Optional[Dict[str, Dict[str, Any]]] = None
    category: Optional[str] = None


EDIT_OPS = ("write", "append", "replace", "sub")


def validate_edits(where: str, edits: Any) -> List[Dict[str, Any]]:
    """Check a list of canned edits. Each edit names a relative `file` and one op:

    - `{"file": f, "write": text}`: create or overwrite f,
    - `{"file": f, "append": text}`: append to f (created if missing),
    - `{"file": f, "replace": old, "with": new}`: replace every literal `old`; must match,
    - `{"file": f, "sub": regex, "with": repl}`: `re.sub` with a multiline regex; must match.
    """
    if not isinstance(edits, list) or not edits:
        raise BenchError(f"{where}: `edits` must be a non-empty list")
    for i, e in enumerate(edits):
        at = f"{where}: edits[{i}]"
        if not isinstance(e, dict) or not isinstance(e.get("file"), str) or not e["file"]:
            raise BenchError(f"{at} needs a string `file`")
        f = Path(e["file"])
        if not f.parts or f.is_absolute() or ".." in f.parts or f.parts[0] == ".git":
            raise BenchError(f"{at}: `file` must be a relative path inside the repository")
        ops = [op for op in EDIT_OPS if op in e]
        if len(ops) != 1:
            raise BenchError(f"{at} needs exactly one of {', '.join(EDIT_OPS)}")
        op = ops[0]
        if not isinstance(e[op], str):
            raise BenchError(f"{at}: `{op}` must be a string")
        if op in ("replace", "sub") and not isinstance(e.get("with"), str):
            raise BenchError(f"{at}: `{op}` needs a string `with`")
        if op == "sub":
            try:
                re.compile(e[op], re.M)
            except re.error as err:
                raise BenchError(f"{at}: bad regex: {err}") from err
    return edits


def apply_edits(wt: Path, edits: List[Dict[str, Any]]) -> None:
    """Replay canned edits in a worktree. A `replace`/`sub` that matches nothing is an
    agent error (the task no longer applies), never a silent no-op."""
    for e in edits:
        path = wt / e["file"]
        if "write" in e:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(e["write"])
            continue
        if "append" in e:
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("a") as fh:
                fh.write(e["append"])
            continue
        try:
            src = path.read_text()
        except OSError as err:
            raise BenchError(f"mock edit: {e['file']}: {err}") from err
        if "replace" in e:
            if e["replace"] not in src:
                raise BenchError(f"mock edit: {e['file']}: text to replace not found")
            src = src.replace(e["replace"], e["with"])
        else:
            try:
                src, n = re.subn(e["sub"], e["with"], src, flags=re.M)
            except re.error as err:
                raise BenchError(f"mock edit: {e['file']}: {err}") from err
            if n == 0:
                raise BenchError(f"mock edit: {e['file']}: pattern not found")
        path.write_text(src)


def estimate_tokens(prompt: str, diff: str) -> Dict[str, int]:
    """Mock token usage: about 4 characters per token. Input is the prompt plus the
    diff the agent had to read and write, output the lines it added. An estimate,
    labelled as such in every report; never a measured count."""
    added = sum(len(line) for line in diff.splitlines() if line.startswith("+") and not line.startswith("+++"))
    return {"input": (len(prompt) + len(diff)) // 4 + 1, "output": added // 4 + 1}


def load_pair(pair_dir: Path) -> Pair:
    path = pair_dir / "pair.json"
    try:
        raw = json.loads(path.read_text())
    except (OSError, ValueError) as e:
        raise BenchError(f"{path}: {e}") from e
    if not isinstance(raw, dict):
        raise BenchError(f"{path}: top level must be an object")

    def need(key: str, typ: type) -> Any:
        v = raw.get(key)
        if not isinstance(v, typ):
            raise BenchError(f"{path}: `{key}` must be a {typ.__name__}")
        return v

    pid = need("id", str)
    if pid != pair_dir.name:
        raise BenchError(f"{path}: id `{pid}` must equal the directory name `{pair_dir.name}`")
    agents_raw = need("agents", list)
    if len(agents_raw) < 2:
        raise BenchError(f"{path}: a pair needs at least 2 agents")
    agents: List[AgentSpec] = []
    for i, a in enumerate(agents_raw):
        if not isinstance(a, dict) or not isinstance(a.get("id"), str) or not isinstance(a.get("prompt"), str):
            raise BenchError(f"{path}: agents[{i}] needs string `id` and `prompt`")
        if not a["id"].replace("-", "").replace("_", "").isalnum():
            raise BenchError(f"{path}: agents[{i}].id must be letters, digits, - or _")
        fake = a.get("fake")
        if fake is not None and (not isinstance(fake, str) or not (pair_dir / fake).is_file()):
            raise BenchError(f"{path}: agents[{i}].fake must name a file in the pair directory")
        edits = a.get("edits")
        if edits is not None:
            if fake is not None:
                raise BenchError(f"{path}: agents[{i}] has both `fake` and `edits`; keep one")
            edits = validate_edits(f"{path}: agents[{i}]", edits)
        headsup_edits = a.get("headsup_edits")
        if headsup_edits is not None:
            headsup_edits = validate_edits(f"{path}: agents[{i}].headsup_edits", headsup_edits)
        delay = a.get("fake_delay", 0.0)
        if not isinstance(delay, (int, float)) or isinstance(delay, bool) or delay < 0:
            raise BenchError(f"{path}: agents[{i}].fake_delay must be a number >= 0")
        agents.append(AgentSpec(a["id"], a["prompt"], fake, float(delay), edits, headsup_edits))
    if len({a.id for a in agents}) != len(agents):
        raise BenchError(f"{path}: agent ids must be unique")
    check = raw.get("check")
    if check is not None and not isinstance(check, str):
        raise BenchError(f"{path}: `check` must be a string or null")
    kind = raw.get("kind", "repo")
    if kind not in KINDS:
        raise BenchError(f"{path}: `kind` must be one of {', '.join(KINDS)}")
    category = raw.get("category")
    if category is not None and category not in CATEGORIES:
        raise BenchError(f"{path}: `category` must be one of {', '.join(CATEGORIES)}")
    repo = raw.get("repo")
    base = pair_dir / "base"
    if repo is not None:
        if not isinstance(repo, dict) or not isinstance(repo.get("url"), str) or not isinstance(repo.get("rev"), str):
            raise BenchError(f"{path}: `repo` needs string `url` and `rev`")
        if not re.fullmatch(r"[0-9a-f]{40}", repo["rev"]):
            # A tag or branch can move; a result must be reproducible from the exact tree.
            raise BenchError(f"{path}: `repo.rev` must pin a full 40-character commit id, not `{repo['rev']}`")
        base_path: Optional[Path] = None
    elif base.is_dir():
        base_path = base
    else:
        raise BenchError(f"{path}: needs a base/ directory or a `repo` object")
    expect = raw.get("expect")
    if expect is not None:
        if not isinstance(expect, dict) or not set(expect) <= set(VARIANTS):
            raise BenchError(f"{path}: `expect` must map modes ({', '.join(VARIANTS)}) to metrics")
        for mode, metrics in expect.items():
            if not isinstance(metrics, dict) or not set(metrics) <= set(EXPECT_KEYS):
                raise BenchError(f"{path}: expect.{mode} takes only {', '.join(EXPECT_KEYS)}")
    return Pair(
        id=pid,
        dir=pair_dir,
        kind=kind,
        language=str(raw.get("language", "")),
        source=str(raw.get("source", "")),
        check=check,
        agents=agents,
        base=base_path,
        repo=repo,
        expect=expect,
        category=category,
    )


def load_pairs(tasks_dir: Path, only: Optional[List[str]] = None, kind: Optional[str] = None) -> List[Pair]:
    if not tasks_dir.is_dir():
        raise BenchError(f"{tasks_dir}: not a directory")
    # Absolute, because fake agents run with their worktree as the working directory.
    tasks_dir = tasks_dir.resolve()
    pairs = [load_pair(d) for d in sorted(tasks_dir.iterdir()) if (d / "pair.json").is_file()]
    if only:
        missing = set(only) - {p.id for p in pairs}
        if missing:
            raise BenchError(f"unknown pair(s): {', '.join(sorted(missing))}")
        pairs = [p for p in pairs if p.id in only]
    if kind:
        pairs = [p for p in pairs if p.kind == kind]
    return pairs


# --------------------------------------------------------------------------- git


def run(cmd: List[str], cwd: Path, env: Dict[str, str], check: bool = True, timeout: Optional[float] = None
        ) -> subprocess.CompletedProcess:
    p = subprocess.run(cmd, cwd=str(cwd), env=env, text=True, capture_output=True, timeout=timeout)
    if check and p.returncode != 0:
        raise BenchError(f"`{' '.join(cmd)}` failed in {cwd}: {p.stderr.strip() or p.stdout.strip()}")
    return p


def git(cwd: Path, env: Dict[str, str], *args: str, check: bool = True) -> subprocess.CompletedProcess:
    return run(["git", *args], cwd, env, check=check)


def commit_all(cwd: Path, env: Dict[str, str], msg: str) -> bool:
    """Commit every change in the worktree. Returns whether anything was committed."""
    git(cwd, env, "add", "-A")
    if git(cwd, env, "diff", "--cached", "--quiet", check=False).returncode == 0:
        return False
    git(cwd, env, "commit", "-q", "--no-verify", "-m", msg)
    return True


# --------------------------------------------------------------------------- tokens


def extract_tokens(stdout: str) -> Optional[Dict[str, int]]:
    """Best-effort token count from an agent's JSON or JSONL output.

    Sums every `usage`-style object (snake_case `input_tokens` / `output_tokens`,
    plus cache input fields) found in the output. Claude Code's `--output-format
    json` has one top-level `usage`; Codex `exec --json` emits one per turn.
    Returns None when the output carries no usage, so unknown is never reported
    as zero.
    """
    docs: List[Any] = []
    try:
        docs.append(json.loads(stdout))
    except ValueError:
        for line in stdout.splitlines():
            line = line.strip()
            if line.startswith("{"):
                try:
                    docs.append(json.loads(line))
                except ValueError:
                    pass
    total = {"input": 0, "output": 0}
    found = False

    def walk(o: Any) -> None:
        nonlocal found
        if isinstance(o, dict):
            if isinstance(o.get("input_tokens"), int) or isinstance(o.get("output_tokens"), int):
                found = True
                for k in ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"):
                    v = o.get(k)
                    if isinstance(v, int):
                        total["input"] += v
                v = o.get("output_tokens")
                if isinstance(v, int):
                    total["output"] += v
                return
            for v in o.values():
                walk(v)
        elif isinstance(o, list):
            for v in o:
                walk(v)

    for d in docs:
        walk(d)
    return total if found else None


# --------------------------------------------------------------------------- episode


@dataclass
class TaskResult:
    id: str
    status: str = "pending"  # merged | conflict_unresolved | merge_error | agent_error | no_changes
    merged: bool = False
    attempts: int = 0
    conflicts: int = 0
    conflicted_files: List[str] = field(default_factory=list)
    # Merges that failed with no unmerged files (a hook or other git error): not conflicts.
    merge_errors: int = 0
    retries: int = 0
    check_passed: Optional[bool] = None
    # `yonk check --json HEAD` on the landed merge commit: {"clear", "findings"}
    # or {"error"}; None when the task did not land or no yonk binary is known.
    yonk_check: Optional[Dict[str, Any]] = None
    # `--score-gate`, yonk mode: whether the merge-check gate (the pre-merge-commit hook
    # `yonk init` installs) stopped the clean merge of this task. None when not scored:
    # the flag is off, git mode, the merge conflicted, or the gated try failed another way.
    gate_blocked: Optional[bool] = None
    # `run --headsup on` with the mock agent: heads-up notes from other agents the harness
    # delivered to this agent before its merge, and whether it replayed its `headsup_edits`.
    headsup_notes: int = 0
    headsup_adapted: bool = False
    agent_seconds: float = 0.0
    tokens: Optional[Dict[str, int]] = None
    error: str = ""


@dataclass
class Config:
    agent: str
    agent_cmd: Optional[List[str]]
    harness: Optional[str]
    yonk: Optional[str]
    workdir: Path
    max_retries: int
    agent_timeout: float
    keep: bool
    # Score the yonk merge-check gate (merges blocked) in yonk mode: `--score-gate`.
    score_gate: bool = False


def agent_command(cfg: Config, prompt: str) -> List[str]:
    tmpl = cfg.agent_cmd or AGENT_TEMPLATES[cfg.agent]["cmd"]
    return [prompt if part == "{prompt}" else part for part in tmpl]


def run_agent(cfg: Config, pair: Pair, spec: AgentSpec, wt: Path, env: Dict[str, str], attempt: int,
              prompt: str, logs: Path) -> Dict[str, Any]:
    """Run one agent attempt in its worktree, then commit what it changed."""
    start = time.monotonic()
    out: Dict[str, Any] = {"ok": True, "tokens": None, "error": ""}
    log = logs / f"{spec.id}.{attempt}.log"
    try:
        # A scripted agent never sleeps for its `fake_delay`: the merge queue orders it on a
        # virtual clock (run_episode), so a real sleep would only add wall time.
        if cfg.agent in SCRIPTED and spec.edits is not None:
            apply_edits(wt, spec.edits)
            log.write_text(f"mock: replayed {len(spec.edits)} canned edit(s)\n")
            p = None
        elif cfg.agent in SCRIPTED:
            if spec.fake is None:
                raise BenchError(f"{pair.id}/{spec.id}: no canned edits or `fake` script for the mock agent")
            aenv = {**env, "YONKBENCH_PAIR_DIR": str(pair.dir), "YONKBENCH_ATTEMPT": str(attempt)}
            p = run(["bash", str(pair.dir / spec.fake)], wt, aenv, check=False, timeout=cfg.agent_timeout)
        else:
            p = run(agent_command(cfg, prompt), wt, env, check=False, timeout=cfg.agent_timeout)
            out["tokens"] = extract_tokens(p.stdout)
        if p is not None:
            log.write_text(f"$ exit {p.returncode}\n--- stdout\n{p.stdout}\n--- stderr\n{p.stderr}\n")
        if p is not None and p.returncode != 0:
            # The log goes with the episode's directory, so the error carries its last lines.
            tail = " | ".join((p.stderr or p.stdout or "").strip().splitlines()[-3:])[:300]
            out.update(ok=False, error=f"agent exited {p.returncode}" + (f": {tail}" if tail else "")
                       + f" (log: {log})")
            # A scripted agent is deterministic: its script failing is the machine's doing
            # (a full disk, say), not an outcome of the task.
            out["harness_error"] = cfg.agent in SCRIPTED
    except subprocess.TimeoutExpired:
        out.update(ok=False, error=f"agent timed out after {cfg.agent_timeout}s")
    except BenchError as e:
        out.update(ok=False, error=str(e))
    except OSError as e:
        # The harness could not write the worktree, its log, or start the agent.
        out.update(ok=False, error=str(e), harness_error=True)
    if out["ok"]:
        try:
            if cfg.agent in SCRIPTED:
                git(wt, env, "add", "-A")
                out["tokens"] = estimate_tokens(prompt, git(wt, env, "diff", "--cached").stdout)
            out["committed"] = commit_all(wt, env, f"yonkbench: {spec.id} attempt {attempt}")
        except (BenchError, OSError) as e:
            # The harness's own git add/commit of the attempt failed: never the agent's doing.
            out.update(ok=False, error=f"committing the attempt: {e}", harness_error=True)
    out["seconds"] = time.monotonic() - start
    return out


AGENT_IDENTITY_ENV = ("YONK_AGENT_ID", "YONK_AGENT")


def make_env(root: Path, yonk_bin: Optional[str]) -> Dict[str, str]:
    """Environment for every git and agent process of an episode.

    Global and system git config are replaced by an empty file so a user-wide
    `yonk setup --global` cannot leak into the `git` baseline.
    """
    gcfg = root / "gitconfig"
    gcfg.write_text("")
    env = {**os.environ, "GIT_CONFIG_GLOBAL": str(gcfg), "GIT_CONFIG_NOSYSTEM": "1",
           "GIT_TERMINAL_PROMPT": "0", "GIT_AUTHOR_NAME": "yonkbench", "GIT_AUTHOR_EMAIL": "yonkbench@localhost",
           "GIT_COMMITTER_NAME": "yonkbench", "GIT_COMMITTER_EMAIL": "yonkbench@localhost"}
    # Inherited identities override the per-worktree yonk.agent setting.
    for key in AGENT_IDENTITY_ENV:
        env.pop(key, None)
    if yonk_bin:
        env["PATH"] = str(Path(yonk_bin).resolve().parent) + os.pathsep + env.get("PATH", "")
    return env


def build_repo(cfg: Config, pair: Pair, mode: str, root: Path, env: Dict[str, str],
               headsup: Optional[str] = None) -> Path:
    """The episode's `main` repository. In yonk mode with `headsup == "off"`, the heads-up
    hooks `yonk init --agent` installs are taken out again (strip_headsup_hooks), so the
    agents get everything else Yonk installs but no notes."""
    main = root / "main"
    if pair.repo is not None:
        # Fetch only the pinned commit: the agents need its tree, not the project's history.
        git(root, env, "init", "-q", "-b", "main", str(main))
        git(main, env, "fetch", "-q", "--depth", "1", pair.repo["url"], pair.repo["rev"])
        git(main, env, "checkout", "-q", "-B", "main", "FETCH_HEAD")
    else:
        assert pair.base is not None
        shutil.copytree(pair.base, main)
        git(main, env, "init", "-q", "-b", "main")
        commit_all(main, env, "yonkbench: base")
    if mode == "yonk":
        cmd = ["yonk", "init"]
        if cfg.harness:
            cmd += ["--agent", "--harness", cfg.harness]
        p = run(cmd, main, env, check=False)
        if p.returncode != 0:
            raise BenchError(f"`{' '.join(cmd)}` failed: {p.stderr.strip()}")
        if headsup == "off":
            strip_headsup_hooks(main)
        commit_all(main, env, "yonkbench: yonk init")
        if headsup == "on" and cfg.harness:
            check_tracked_hooks(main, env)
    if git(main, env, "rev-parse", "--verify", "-q", "HEAD", check=False).returncode != 0:
        raise BenchError(f"{pair.id}: base has no files to commit")
    return main


# --------------------------------------------------------------------------- heads-up

# Where `yonk init --agent` writes agent hooks: JSON files under these directories with a
# `hooks` object of events, each a list of hook entries (Cursor) or of matcher groups whose
# own `hooks` list holds the entries (Claude Code, Codex, Grok Build).
HOOK_DIRS = (".claude", ".codex", ".cursor", ".grok", ".gemini")
HEADSUP_CMD = re.compile(r"\byonk\b.*\bheadsup\b|yonk-headsup")


def _headsup_hook(h: Any) -> bool:
    return isinstance(h, dict) and isinstance(h.get("command"), str) and bool(HEADSUP_CMD.search(h["command"]))


def _hook_config(path: Path) -> Optional[Dict[str, Any]]:
    try:
        doc = json.loads(path.read_text())
    except (OSError, ValueError):
        return None
    return doc if isinstance(doc, dict) and isinstance(doc.get("hooks"), dict) else None


def hook_files(repo: Path) -> List[Path]:
    return [f for d in HOOK_DIRS if (repo / d).is_dir() for f in sorted((repo / d).rglob("*.json"))]


def headsup_commands(path: Path) -> List[str]:
    commands = []
    for groups in (_hook_config(path) or {}).get("hooks", {}).values():
        for group in groups if isinstance(groups, list) else []:
            if _headsup_hook(group):
                commands.append(group["command"])
            hooks = group.get("hooks") if isinstance(group, dict) else None
            if isinstance(hooks, list):
                commands.extend(h["command"] for h in hooks if _headsup_hook(h))
    return commands


def check_tracked_hooks(repo: Path, env: Dict[str, str]) -> None:
    tracked = set(git(repo, env, "ls-files", "-z").stdout.split("\0"))
    required = set()
    for path in hook_files(repo):
        if not _hook_config(path):
            continue
        relative = path.relative_to(repo)
        required.add(str(relative))
        for cmd in headsup_commands(path):
            if "yonk-headsup.py" in cmd:
                directory = next((d for d in HOOK_DIRS if f"{d}/hooks/yonk-headsup.py" in cmd),
                                 relative.parts[0])
                required.add(f"{directory}/hooks/yonk-headsup.py")
    missing = sorted(required - tracked)
    if missing:
        raise BenchError("hook files missing from git index: " + ", ".join(missing))


def count_headsup_hooks(repo: Path) -> int:
    return sum(len(headsup_commands(path)) for path in hook_files(repo))


def headsup_hooks_seen(worktrees: Dict[str, Path]) -> int:
    return max((count_headsup_hooks(wt) for wt in worktrees.values()), default=0)


def strip_headsup_hooks(repo: Path) -> int:
    """Remove every hook that runs `yonk headsup` from the repo's agent hook files, keeping
    every other hook (`run --headsup off`). A group or event left empty is dropped too.
    Returns how many hooks were removed."""
    removed = 0
    for path in hook_files(repo):
        doc = _hook_config(path)
        if doc is None:
            continue
        changed = False
        for event in list(doc["hooks"]):
            groups = doc["hooks"][event]
            if not isinstance(groups, list):
                continue
            kept = []
            for g in groups:
                if _headsup_hook(g):
                    removed, changed = removed + 1, True
                    continue
                hooks = g.get("hooks") if isinstance(g, dict) else None
                if isinstance(hooks, list) and any(_headsup_hook(h) for h in hooks):
                    rest = [h for h in hooks if not _headsup_hook(h)]
                    removed, changed = removed + len(hooks) - len(rest), True
                    if not rest:
                        continue
                    g = {**g, "hooks": rest}
                kept.append(g)
            if kept:
                doc["hooks"][event] = kept
            else:
                del doc["hooks"][event]
        if changed:
            path.write_text(json.dumps(doc, indent=2) + "\n")
    return removed


def headsup_queue_counts(main: Path) -> Dict[str, int]:
    """Notes queued and delivered in the episode, read from the repo's heads-up queue
    (`<git common dir>/yonk/headsup/<agent>.jsonl`, one note per line). Counts what any
    sender and receiver did, the harness's mock delivery and a real agent's hooks alike.

    `queued` and `delivered` count notes from one agent to another; a note the scan
    addresses to its own sender (code in its own worktree that uses what it changed) is
    counted apart, in `self`."""
    queued = delivered = own = 0
    qdir = main / ".git" / "yonk" / "headsup"
    for f in sorted(qdir.glob("*.jsonl")) if qdir.is_dir() else []:
        try:
            lines = f.read_text().splitlines()
        except OSError:
            continue
        for line in lines:
            try:
                note = json.loads(line)
            except ValueError:
                continue
            if not isinstance(note, dict):
                continue
            if note.get("from_agent") == note.get("to_agent"):
                own += 1
                continue
            queued += 1
            delivered += note.get("delivered") is not None
    return {"queued": queued, "delivered": delivered, "self": own}


def yonk_headsup(yonk: str, wt: Path, env: Dict[str, str], *args: str, timeout: float) -> str:
    """Run `yonk headsup <args>` in an agent's worktree; its stdout. A failure is a
    BenchError: the mock run's delivery must work or the episode is not scored."""
    try:
        p = subprocess.run([yonk, "headsup", *args], cwd=str(wt), env=env, capture_output=True, text=True,
                           timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise BenchError(f"yonk headsup {' '.join(args)}: {e}") from e
    if p.returncode != 0:
        raise BenchError(f"yonk headsup {' '.join(args)} failed in {wt.name}: "
                         f"{(p.stderr or p.stdout).strip()[:300]}")
    return p.stdout


def deliver_headsup(cfg: Config, pair: Pair, spec: AgentSpec, r: "TaskResult", wt: Path,
                    env: Dict[str, str], logs: Path) -> Optional[Dict[str, int]]:
    """The heads-up hooks, played by the harness for the mock agent (`run --headsup on`).

    Send: `yonk headsup scan` in the agent's worktree queues a note for every other agent
    whose own code uses a function this agent changed the contract of. Receive: `yonk
    headsup` prints this agent's pending notes and marks them delivered. With notes and
    `headsup_edits`, the mock adapts its code to them (once) and commits; returns the
    estimated tokens of reading the notes and making that edit, or None when it did not.
    """
    assert cfg.yonk is not None
    yonk_headsup(cfg.yonk, wt, env, "scan", timeout=cfg.agent_timeout)
    pending = json.loads(yonk_headsup(cfg.yonk, wt, env, "--peek", "--json", timeout=cfg.agent_timeout) or "{}")
    notes = pending.get("notes") if isinstance(pending, dict) else None
    if not isinstance(notes, list) or not notes:
        return None
    text = yonk_headsup(cfg.yonk, wt, env, timeout=cfg.agent_timeout)
    with (logs / f"{spec.id}.headsup.log").open("a") as fh:
        fh.write(text)
    # Notes from the agent's own change (its own code using what it changed) need no adapting.
    others = [n for n in notes if isinstance(n, dict) and n.get("from_agent") != spec.id]
    r.headsup_notes += len(others)
    if not others or not spec.headsup_edits or r.headsup_adapted:
        return None
    apply_edits(wt, spec.headsup_edits)
    git(wt, env, "add", "-A")
    tokens = estimate_tokens(HEADSUP_PROMPT.format(notes=text.strip(), prompt=spec.prompt),
                             git(wt, env, "diff", "--cached").stdout)
    commit_all(wt, env, f"yonkbench: {spec.id} adapts to a heads-up note")
    r.headsup_adapted = True
    return tokens


# How much of a check's output its diagnostics keep: the tail is enough to tell a
# failed test from a compile error or a toolchain failure, and bounded for a results
# file or an assertion message.
CHECK_DETAIL_CHARS = 2000


def check_detail(stdout: Any, stderr: Any) -> str:
    """The last lines of a check's stdout+stderr (bytes or str), decoded lossily and
    bounded: a failing check's own words, kept so the failure can be explained without
    rerunning it (bead yonk-hvg0)."""

    def dec(b: Any) -> str:
        if isinstance(b, bytes):
            return b.decode("utf-8", errors="replace")
        return b or ""

    text = (dec(stdout) + "\n" + dec(stderr)).strip()
    tail = "\n".join(text.splitlines()[-12:])
    return tail if len(tail) <= CHECK_DETAIL_CHARS else "..." + tail[-CHECK_DETAIL_CHARS:]


@dataclass
class CheckOutcome:
    """One run of a pair's check: the verdict plus enough of the run itself -- exit
    status, timeout, bounded output tail -- to explain a failure later. `passed` is
    None when the pair has no check. Truthy exactly when the check passed, like the
    Optional[bool] this replaced."""
    passed: Optional[bool]
    exit_code: Optional[int] = None  # the check's exit status; None when it timed out or never ran
    timed_out: bool = False
    seconds: float = 0.0
    detail: str = ""

    @property
    def infrastructure_failure(self) -> bool:
        """Whether the check never produced a verdict about the code: it timed out, a
        signal killed it (128+N through a shell, or a negative returncode), or the
        shell could not run it at all (126 not executable, 127 not found). A check
        that ran and exited 1 -- a failed test or a compile error -- is a verdict
        about the merged code, never an infrastructure failure."""
        if self.passed is None:
            return False
        if self.timed_out:
            return True
        return self.exit_code is None or self.exit_code < 0 or self.exit_code >= 126

    def __bool__(self) -> bool:
        return bool(self.passed)


def run_check(pair: Pair, main: Path, env: Dict[str, str], timeout: float) -> CheckOutcome:
    """Run the pair's check in `main`. A timeout or a nonzero exit is a failed check
    (never a pass); the outcome keeps the exit status and the check's own output tail
    so a failure -- a broken test, a compile error, or the machine running out of
    room mid-check (bead yonk-hvg0) -- can be told apart after the fact."""
    if pair.check is None:
        return CheckOutcome(passed=None)
    start = time.monotonic()
    try:
        p = subprocess.run(pair.check, shell=True, cwd=str(main), env=env, capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired as e:
        tail = check_detail(getattr(e, "output", None), getattr(e, "stderr", None))
        note = f"`{pair.check}` timed out after {timeout:g}s"
        return CheckOutcome(passed=False, timed_out=True, seconds=time.monotonic() - start,
                            detail=note + (":\n" + tail if tail else ""))
    except OSError as e:
        return CheckOutcome(passed=False, exit_code=None, seconds=time.monotonic() - start,
                            detail=f"`{pair.check}` could not start: {e}")
    out = CheckOutcome(passed=p.returncode == 0, exit_code=p.returncode, seconds=time.monotonic() - start)
    if not out.passed:
        tail = check_detail(p.stdout, p.stderr)
        note = f"`{pair.check}` exited {p.returncode}"
        out.detail = note + (":\n" + tail if tail else "")
    return out


def run_yonk_check(yonk: Optional[str], main: Path, env: Dict[str, str], timeout: float
                   ) -> Optional[Dict[str, Any]]:
    """`yonk check` on the merge commit just landed on `main` (HEAD).

    Returns {"clear": bool, "findings": [...]}, or {"error": str} when the
    check could not run; None without a yonk binary. Exit 2 means findings,
    not failure.
    """
    if not yonk:
        return None
    try:
        p = subprocess.run([yonk, "check", "--json", "HEAD"], cwd=str(main), env=env, capture_output=True,
                           text=True, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as e:
        return {"error": f"yonk check: {e}"}
    if p.returncode not in (0, 2):
        return {"error": (p.stderr.strip() or p.stdout.strip() or f"yonk check exited {p.returncode}")[:500]}
    try:
        v = json.loads(p.stdout)
    except ValueError:
        return {"error": "yonk check: unparsable JSON output"}
    if not isinstance(v, dict) or not isinstance(v.get("clear"), bool):
        return {"error": "yonk check: unexpected JSON output"}
    findings = [{k: f.get(k) for k in ("kind", "path", "symbol", "message")}
                for f in v.get("findings") or [] if isinstance(f, dict)]
    return {"clear": v["clear"], "findings": findings}


def git_error(p: subprocess.CompletedProcess) -> str:
    """The message of a failed git command, shortened for the results file."""
    msg = (p.stderr or "").strip() or (p.stdout or "").strip() or f"exit {p.returncode}"
    return msg if len(msg) <= 500 else msg[:497] + "..."


def record_merge_error(r: "TaskResult", p: subprocess.CompletedProcess) -> None:
    """A merge that failed with no unmerged files: its own outcome, never a conflict."""
    r.merge_errors += 1
    r.status, r.error = "merge_error", git_error(p)


# The first line `yonk check --hook pre-merge-commit` prints when it stops a merge
# (crates/yonk/src/check.rs, write_hook_report): how a gated merge that failed is told
# apart from one some other hook or git error stopped.
GATE_STOPPED = "yonk check: merge commit stopped"


def gated_merge(main: Path, env: Dict[str, str], branch: str
                ) -> Tuple[Optional[bool], Optional[subprocess.CompletedProcess]]:
    """Try merging `branch` into main with the hooks on, so the merge-check gate runs.

    Returns (blocked, landed): (False, the merge) when it landed; (True, None) when
    the gate stopped it; (None, None) when it conflicted or failed another way.
    A merge that did not land is undone, so the caller merges again as usual.
    """
    g = git(main, env, "merge", "--no-ff", "--no-edit", branch, check=False)
    if g.returncode == 0:
        return False, g
    unmerged = git(main, env, "diff", "--name-only", "--diff-filter=U", check=False).stdout.split()
    if git(main, env, "merge", "--abort", check=False).returncode != 0:
        # No merge state to abort (git failed before merging): main has no work of its own.
        git(main, env, "reset", "-q", "--hard", "HEAD", check=False)
    blocked = not unmerged and GATE_STOPPED in (g.stderr or "")
    return (True if blocked else None), None


def gate_blocked(t: Dict[str, Any]) -> bool:
    return t.get("gate_blocked") is True


def check_flagged(t: Dict[str, Any]) -> bool:
    """Whether `yonk check` flagged the task's landed merge as a possible break."""
    yc = t.get("yonk_check")
    return isinstance(yc, dict) and yc.get("clear") is False


@dataclass
class Baseline:
    """A repo task's check run once on its pinned commit, before any agent."""
    pair: str
    passed: bool
    seconds: float
    detail: str = ""  # why it failed: the check's last output lines, or the fetch error


def needs_baseline(pair: Pair) -> bool:
    return pair.repo is not None and pair.check is not None


def run_baseline(cfg: Config, pair: Pair) -> Baseline:
    """Run `pair`'s check on its pinned commit, as built for the `git` mode.

    Never raises for a broken task: a fetch error or a failing or timed-out
    check is a failed baseline with the reason in `detail`.
    """
    assert needs_baseline(pair) and pair.check is not None and pair.repo is not None
    root = cfg.workdir / pair.id / "baseline"
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True)
    start = time.monotonic()
    try:
        env = make_env(root, None)
        main = build_repo(cfg, pair, "git", root, env)
        try:
            p = subprocess.run(pair.check, shell=True, cwd=str(main), env=env, capture_output=True,
                               text=True, timeout=cfg.agent_timeout)
        except subprocess.TimeoutExpired:
            return Baseline(pair.id, False, time.monotonic() - start,
                            f"`{pair.check}` timed out after {cfg.agent_timeout:g}s")
        tail = "\n".join((p.stdout + p.stderr).strip().splitlines()[-15:])
        detail = "" if p.returncode == 0 else f"`{pair.check}` exited {p.returncode}:\n{tail}"
        return Baseline(pair.id, p.returncode == 0, time.monotonic() - start, detail)
    except (BenchError, OSError, subprocess.SubprocessError) as e:
        return Baseline(pair.id, False, time.monotonic() - start, f"could not build the pinned commit: {e}")
    finally:
        if not cfg.keep:
            shutil.rmtree(root, ignore_errors=True)


def run_baselines(cfg: Config, pairs: List[Pair], jobs: int) -> Dict[str, Baseline]:
    """The baseline of every pinned repo task in `pairs`, once each, keyed by pair id."""
    todo = [p for p in pairs if needs_baseline(p)]
    out: Dict[str, Baseline] = {}
    if not todo:
        return out
    with cf.ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
        for b in pool.map(lambda p: run_baseline(cfg, p), todo):
            out[b.pair] = b
            rev = next(p.repo["rev"] for p in todo if p.id == b.pair)  # type: ignore[index]
            verdict = "passes" if b.passed else "FAILS"
            print(f"yonkbench: baseline {b.pair}: check {verdict} on pinned commit {rev[:12]} "
                  f"({b.seconds:.1f}s)", file=sys.stderr)
            if not b.passed:
                print("    " + b.detail.replace("\n", "\n    "), file=sys.stderr)
    return out


def episode_variant(mode: str, headsup: Optional[str]) -> str:
    """The report row an episode belongs to: its mode, or `yonk+headsup` with heads-up on."""
    return HEADSUP_VARIANT if mode == "yonk" and headsup == "on" else mode


WORKTREE_ATTEMPTS = 3


def add_worktree(cfg: Config, pair: Pair, mode: str, root: Path, main: Path,
                 env: Dict[str, str], aid: str, wt: Path) -> None:
    """Create agent `aid`'s worktree, retrying a failed `git worktree add` (slow or
    contended disk, a stale index.lock). The branch is made once, so a retry never fails
    with "branch already exists". If every attempt fails the episode is raised, never
    scored without its worktree."""
    git(main, env, "branch", "-f", f"agent/{aid}", "main")
    last: Optional[Exception] = None
    for attempt in range(1, WORKTREE_ATTEMPTS + 1):
        try:
            git(main, env, "worktree", "add", "-q", str(wt), f"agent/{aid}")
            return
        except (BenchError, OSError) as e:
            last = e
            git(main, env, "worktree", "remove", "--force", "--force", str(wt), check=False)
            shutil.rmtree(wt, ignore_errors=True)
            git(main, env, "worktree", "prune", check=False)
            if attempt < WORKTREE_ATTEMPTS:
                time.sleep(0.25 * attempt)
    if not cfg.keep:
        shutil.rmtree(root, ignore_errors=True)
    raise BenchError(f"{pair.id} [{mode}]: could not create the worktree for agent {aid} after "
                     f"{WORKTREE_ATTEMPTS} attempts, so the episode is not scored: {last}")


class EpisodeSetup(NamedTuple):
    root: Path
    logs: Path
    env: Dict[str, str]
    main: Path
    worktrees: Dict[str, Path]
    hooks: Optional[int]


def prepare_episode(cfg: Config, pair: Pair, mode: str, headsup: Optional[str]) -> EpisodeSetup:
    headsup_on = headsup == "on"
    root = cfg.workdir / pair.id / episode_variant(mode, headsup)
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True)
    logs = root / "logs"
    logs.mkdir()
    env = make_env(root, cfg.yonk if mode == "yonk" else None)
    if mode == "yonk" and not cfg.yonk:
        raise BenchError("yonk mode needs the yonk binary (--yonk or on PATH)")
    main = build_repo(cfg, pair, mode, root, env, headsup)
    if headsup_on:
        # Each worktree names its agent (`yonk.agent`), so heads-up notes are addressed to
        # and sent from the pair's agent ids, not worktree paths.
        git(main, env, "config", "extensions.worktreeConfig", "true")

    worktrees: Dict[str, Path] = {}
    for a in pair.agents:
        wt = root / f"wt-{a.id}"
        add_worktree(cfg, pair, mode, root, main, env, a.id, wt)
        if headsup_on:
            git(wt, env, "config", "--worktree", "yonk.agent", a.id)
        worktrees[a.id] = wt

    hooks = headsup_hooks_seen(worktrees) if mode == "yonk" and cfg.harness else None
    return EpisodeSetup(root, logs, env, main, worktrees, hooks)


def run_episode(cfg: Config, pair: Pair, mode: str, headsup: Optional[str] = None,
                diag: Optional[Dict[str, Any]] = None, prepared: Optional[EpisodeSetup] = None) -> Dict[str, Any]:
    """One episode of `pair` in `mode`. `headsup` (yonk mode only; default off): with "on",
    heads-up notes reach the agents, through the hooks `yonk init --agent` installs for a
    real agent, or through the harness playing those hooks for the mock (deliver_headsup);
    with "off", the heads-up hooks are taken out and nothing is delivered. `diag` (optional,
    for tests and debugging): when a dict is given, every pair-check run is recorded in it
    under `checks` -- pair, mode, stage, agent, verdict, exit status, timeout and the
    check's bounded output -- so a failing assertion can carry why a check failed. The
    published episode schema does not change."""
    if headsup is not None and headsup not in HEADSUP:
        raise BenchError(f"heads-up must be one of {', '.join(HEADSUP)}, not {headsup!r}")
    headsup = (headsup or "off") if mode == "yonk" else None
    headsup_on = headsup == "on"
    root, logs, env, main, worktrees, hooks = prepared or prepare_episode(cfg, pair, mode, headsup)

    results = {a.id: TaskResult(a.id) for a in pair.agents}
    specs = {a.id: a for a in pair.agents}
    # `wall_seconds` deliberately excludes repo and worktree setup.
    start = time.monotonic()
    pool = cf.ThreadPoolExecutor(max_workers=len(pair.agents))
    pending: Dict[cf.Future, str] = {}
    # A scripted (mock) run lands branches in virtual-clock order, not real finish order:
    # each attempt is due at the virtual time it was started plus its agent's `fake_delay`,
    # ties go to the earlier start. Real finish order depends on thread scheduling and on
    # how long each merge and check took, so a mock episode's conflict count would vary
    # from run to run; the virtual clock makes it the same every time.
    scripted = cfg.agent in SCRIPTED
    due: Dict[cf.Future, Tuple[float, int]] = {}
    vnow = 0.0

    def record_check(stage: str, aid: Optional[str], outcome: CheckOutcome) -> CheckOutcome:
        """Keep a check's run in the caller's `diag` sink (never in the episode)."""
        if diag is not None:
            diag.setdefault("checks", []).append({
                "pair": pair.id, "mode": mode, "stage": stage, "agent": aid,
                "passed": outcome.passed, "exit_code": outcome.exit_code,
                "timed_out": outcome.timed_out, "seconds": round(outcome.seconds, 2),
                "detail": outcome.detail,
            })
        return outcome

    def submit(aid: str, prompt: str) -> None:
        r = results[aid]
        r.attempts += 1
        fut = pool.submit(run_agent, cfg, pair, specs[aid], worktrees[aid], env, r.attempts, prompt, logs)
        pending[fut] = aid
        due[fut] = (vnow + specs[aid].fake_delay, len(due))

    for a in pair.agents:
        submit(a.id, PREAMBLE + a.prompt)

    # The merge queue: branches land on main one at a time, in finish order (virtual
    # finish order in a scripted run).
    while pending:
        if scripted:
            nxt = min(pending, key=due.__getitem__)
            vnow = due[nxt][0]
            done = {nxt}
        else:
            done, _ = cf.wait(list(pending), return_when=cf.FIRST_COMPLETED)
        for fut in done:
            aid = pending.pop(fut)
            r, spec, wt = results[aid], specs[aid], worktrees[aid]
            out = fut.result()
            r.agent_seconds += out["seconds"]
            if out["tokens"] is not None:
                r.tokens = r.tokens or {"input": 0, "output": 0}
                r.tokens["input"] += out["tokens"]["input"]
                r.tokens["output"] += out["tokens"]["output"]
            if not out["ok"] and scripted and out.get("harness_error"):
                # A mock run must come out the same every time. A mock attempt that failed for a
                # reason outside the task (a full disk, a git that cannot write) would otherwise be
                # scored as an agent error and quietly change the episode's counts (bead yonk-88th).
                pool.shutdown(wait=True)
                if not cfg.keep:
                    shutil.rmtree(root, ignore_errors=True)
                raise BenchError(f"{pair.id} [{mode}]: mock agent {aid} attempt {r.attempts} failed outside "
                                 f"the task, so the episode is not scored: {out['error']}")
            if not out["ok"]:
                r.status, r.error = "agent_error", out["error"]
                continue
            if headsup_on and scripted:
                # Every mock agent's edits are in its worktree before anyone sends or reads a
                # note, so what the scan finds does not depend on thread timing.
                cf.wait(list(pending))
                try:
                    tok = deliver_headsup(cfg, pair, spec, r, wt, env, logs)
                except (BenchError, OSError, ValueError) as e:
                    pool.shutdown(wait=True)
                    if not cfg.keep:
                        shutil.rmtree(root, ignore_errors=True)
                    raise BenchError(f"{pair.id} [{mode}, heads-up on]: heads-up delivery to {aid} failed, so "
                                     f"the episode is not scored: {e}") from e
                if tok is not None:
                    r.tokens = r.tokens or {"input": 0, "output": 0}
                    r.tokens["input"] += tok["input"]
                    r.tokens["output"] += tok["output"]
            if git(main, env, "rev-list", "--count", f"main..agent/{aid}").stdout.strip() == "0":
                r.status = "no_changes"
                continue
            # --no-verify: `yonk init` installs a pre-merge-commit hook that runs `yonk check` and
            # stops a merge it flags. The harness must land every clean merge and score breaks
            # itself (the pair's check plus run_yonk_check below), the same way in both modes;
            # otherwise a flagged merge is aborted as if it conflicted and the fake agent redoes
            # its edit on the new main, which hides the very break the pair exists to measure.
            m = None
            if cfg.score_gate and mode == "yonk":
                r.gate_blocked, m = gated_merge(main, env, f"agent/{aid}")
            if m is None:
                m = git(main, env, "merge", "--no-ff", "--no-edit", "--no-verify", f"agent/{aid}", check=False)
            if m.returncode == 0:
                r.status, r.merged = "merged", True
                outcome = record_check("merge", aid, run_check(pair, main, env, cfg.agent_timeout))
                r.check_passed = outcome.passed
                if scripted and outcome.infrastructure_failure:
                    # A mock run must come out the same every time (bead yonk-88th): a check
                    # that timed out, was killed, or could not run at all is the machine's
                    # doing, not the task's, and scoring it as a break would quietly change
                    # the episode's counts. Fail the episode loudly, with the check's output.
                    pool.shutdown(wait=True)
                    if not cfg.keep:
                        shutil.rmtree(root, ignore_errors=True)
                    raise BenchError(f"{pair.id} [{mode}]: the check after merging {aid} never ran to a "
                                     f"verdict, so the episode is not scored: {outcome.detail}")
                r.yonk_check = run_yonk_check(cfg.yonk, main, env, cfg.agent_timeout)
                continue
            files = git(main, env, "diff", "--name-only", "--diff-filter=U", check=False).stdout.split()
            git(main, env, "merge", "--abort", check=False)
            if not files:
                # Nothing to resolve (a hook refused the merge, or git failed before merging):
                # not a conflict, and a retry would hit the same error.
                record_merge_error(r, m)
                continue
            r.conflicts += 1
            r.conflicted_files = sorted(set(r.conflicted_files) | set(files))
            if r.retries >= cfg.max_retries:
                r.status = "conflict_unresolved"
                continue
            r.retries += 1
            if scripted:
                # A scripted agent cannot read conflict markers: it redoes its edit on the new main.
                git(wt, env, "reset", "-q", "--hard", "main")
                submit(aid, PREAMBLE + spec.prompt)
            else:
                pm = git(wt, env, "merge", "--no-edit", "--no-verify", "main", check=False)
                if pm.returncode == 0:
                    # Main merged cleanly into the branch this time: queue the merge again, no agent run.
                    r.attempts += 1
                    fut2: cf.Future = cf.Future()
                    fut2.set_result({"ok": True, "tokens": None, "error": "", "seconds": 0.0})
                    pending[fut2] = aid
                else:
                    unresolved = git(wt, env, "diff", "--name-only", "--diff-filter=U", check=False).stdout.split()
                    if not unresolved:
                        git(wt, env, "merge", "--abort", check=False)
                        record_merge_error(r, pm)
                        continue
                    submit(aid, RESOLVE_PROMPT.format(files=", ".join(unresolved) or "(see git status)",
                                                      prompt=spec.prompt))
    pool.shutdown()
    wall = time.monotonic() - start

    final_outcome = record_check("final", None, run_check(pair, main, env, cfg.agent_timeout))
    final_check = final_outcome.passed
    if scripted and final_outcome.infrastructure_failure:
        # As above for the merge checks: the episode is not scored, and the check's
        # own output says what the machine did. The pool is already shut down.
        if not cfg.keep:
            shutil.rmtree(root, ignore_errors=True)
        raise BenchError(f"{pair.id} [{mode}]: the final check never ran to a verdict, so the "
                         f"episode is not scored: {final_outcome.detail}")
    queue = headsup_queue_counts(main) if mode == "yonk" else None
    tasks = [asdict(results[a.id]) for a in pair.agents]
    tok = [t["tokens"] for t in tasks if t["tokens"] is not None]
    episode = {
        "schema": SCHEMA,
        "pair": pair.id,
        "kind": pair.kind,
        "language": pair.language,
        "mode": mode,
        "agent": cfg.agent,
        "dry_run": cfg.agent in SCRIPTED,
        # Scripted mock agent: canned edits, estimated tokens. Never a result.
        "mock": cfg.agent in SCRIPTED,
        "harness": cfg.harness if mode == "yonk" else None,
        "yonk_version": yonk_version(cfg.yonk) if mode == "yonk" else None,
        "wall_seconds": round(wall, 3),
        "tasks_total": len(tasks),
        "tasks_merged": sum(t["merged"] for t in tasks),
        "conflicts": sum(t["conflicts"] for t in tasks),
        "retries": sum(t["retries"] for t in tasks),
        "merge_errors": sum(t["merge_errors"] for t in tasks),
        "broken_merges": sum(1 for t in tasks if t["merged"] and t["check_passed"] is False),
        "final_check_passed": final_check,
        # yonk check on every landed merge: None when it did not run (no yonk binary).
        "yonk_check_runs": sum(1 for t in tasks if t["yonk_check"] is not None),
        "yonk_check_errors": sum(1 for t in tasks if t["yonk_check"] is not None and "error" in t["yonk_check"]),
        "yonk_check_flagged": sum(1 for t in tasks if check_flagged(t)),
        "broken_merges_flagged": sum(1 for t in tasks
                                     if t["merged"] and t["check_passed"] is False and check_flagged(t)),
        # `--score-gate` (yonk mode only): the merge-check gate's verdict on each clean merge.
        "gate_scored": cfg.score_gate and mode == "yonk",
        "merges_gated": sum(1 for t in tasks if t["gate_blocked"] is not None),
        "merges_blocked": sum(1 for t in tasks if gate_blocked(t)),
        "broken_merges_blocked": sum(1 for t in tasks
                                     if t["merged"] and t["check_passed"] is False and gate_blocked(t)),
        "tokens": ({"input": sum(t["input"] for t in tok), "output": sum(t["output"] for t in tok)}
                   if tok else None),
        # `run --headsup` (yonk mode; None in git mode): whether notes reached the agents, how
        # many heads-up hooks `yonk init --agent` left installed (None without a harness: the
        # mock gets its notes from the harness), and the notes queued and delivered.
        "headsup": headsup,
        "headsup_hooks": hooks,
        "headsup_notes_queued": queue["queued"] if queue else None,
        "headsup_notes_delivered": queue["delivered"] if queue else None,
        "headsup_self_notes": queue["self"] if queue else None,
        "headsup_adapted": sum(1 for t in tasks if t["headsup_adapted"]),
        "tasks": tasks,
    }
    if not cfg.keep:
        shutil.rmtree(root, ignore_errors=True)
    return episode


def yonk_version(yonk: Optional[str]) -> Optional[str]:
    if not yonk:
        return None
    try:
        p = subprocess.run([yonk, "--version"], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return p.stdout.strip() or None


# --------------------------------------------------------------------------- report


def load_results(paths: List[Path]) -> List[Dict[str, Any]]:
    eps: List[Dict[str, Any]] = []
    for p in paths:
        try:
            text = p.read_text()
        except OSError as e:
            raise BenchError(f"{p}: {e}") from e
        for n, line in enumerate(text.splitlines(), 1):
            if not line.strip():
                continue
            try:
                ep = json.loads(line)
            except ValueError as e:
                raise BenchError(f"{p}:{n}: {e}") from e
            if (not isinstance(ep, dict) or ep.get("schema") != SCHEMA or ep.get("mode") not in MODES
                    or ep.get("headsup") not in (None, *HEADSUP)):
                raise BenchError(f"{p}:{n}: not a YonkBench episode (schema {SCHEMA})")
            eps.append(ep)
    return eps


def summarize(eps: List[Dict[str, Any]]) -> Dict[str, Dict[str, Any]]:
    out: Dict[str, Dict[str, Any]] = {}
    for mode in VARIANTS:
        es = [e for e in eps if variant(e) == mode]
        if not es:
            continue
        toks = [e["tokens"] for e in es if e.get("tokens")]
        tok_tasks = sum(e["tasks_total"] for e in es if e.get("tokens"))
        walls = [e["wall_seconds"] for e in es]
        out[mode] = {
            "episodes": len(es),
            "pairs": len({e["pair"] for e in es}),
            "tasks_total": sum(e["tasks_total"] for e in es),
            "tasks_merged": sum(e["tasks_merged"] for e in es),
            "conflicts": sum(e["conflicts"] for e in es),
            "retries": sum(e["retries"] for e in es),
            # Episodes recorded before merge errors were counted have none.
            "merge_errors": sum(e.get("merge_errors", 0) for e in es),
            "broken_merges": sum(e["broken_merges"] for e in es),
            # Episodes from before yonk check was recorded, or without a yonk
            # binary, count as not run (never as "flagged nothing").
            "yonk_check_runs": sum(e.get("yonk_check_runs", 0) for e in es),
            "yonk_check_flagged": sum(e.get("yonk_check_flagged", 0) for e in es),
            "broken_merges_flagged": sum(e.get("broken_merges_flagged", 0) for e in es),
            # `--score-gate`: episodes without it (or recorded before it) are not scored.
            "gate_scored": sum(1 for e in es if e.get("gate_scored")),
            "merges_gated": sum(e.get("merges_gated", 0) for e in es),
            "merges_blocked": sum(e.get("merges_blocked", 0) for e in es),
            "broken_merges_blocked": sum(e.get("broken_merges_blocked", 0) for e in es),
            "wall_seconds_total": round(sum(walls), 1),
            "wall_seconds_median": round(statistics.median(walls), 1),
            "tokens_total": (sum(t["input"] + t["output"] for t in toks) if toks else None),
            "tokens_episodes": len(toks),
            # Over the tasks of the episodes that reported tokens: unknown is never zero.
            "tokens_per_task": (round(sum(t["input"] + t["output"] for t in toks) / tok_tasks)
                                if toks and tok_tasks else None),
            # `run --headsup`: notes delivered (episodes recorded before it count none) and the
            # mock tasks that adapted to one.
            "headsup_notes_delivered": (sum(e["headsup_notes_delivered"] for e in es
                                            if e.get("headsup_notes_delivered") is not None)
                                        if any(e.get("headsup_notes_delivered") is not None for e in es)
                                        else None),
            "headsup_adapted": sum(e.get("headsup_adapted") or 0 for e in es),
            "dry_run": any(e.get("dry_run") for e in es),
            "mock": any(e.get("mock") or e.get("dry_run") for e in es),
        }
    return out


def flagged_cell(v: Dict[str, Any]) -> str:
    """`flagged / landed merges checked (broken merges flagged)`, or n/a when yonk check never ran."""
    runs = v.get("yonk_check_runs", 0)
    if not runs:
        return "n/a"
    return f"{v.get('yonk_check_flagged', 0)} / {runs} ({v.get('broken_merges_flagged', 0)} broken)"


def gate_cell(v: Dict[str, Any]) -> str:
    """`blocked / clean merges gated (broken merges blocked)`, or n/a when the gate was not scored."""
    if not v.get("gate_scored"):
        return "n/a"
    return f"{v.get('merges_blocked', 0)} / {v.get('merges_gated', 0)} ({v.get('broken_merges_blocked', 0)} broken)"


def variant(e: Dict[str, Any]) -> str:
    return episode_variant(e["mode"], e.get("headsup"))


def headsup_cells(v: Dict[str, Any], mock: bool) -> str:
    """` notes delivered | tokens per task |` for a run with `--headsup on`."""
    tpt = v.get("tokens_per_task")
    tok = "n/a" if tpt is None else f"{'~' if mock else ''}{tpt:,}"
    notes = v.get("headsup_notes_delivered")
    return f" {'n/a' if notes is None else notes} | {tok} |"


def render_report(eps: List[Dict[str, Any]]) -> str:
    s = summarize(eps)
    # The gate column only appears for runs that scored it (`run --score-gate`).
    gate = any(e.get("gate_scored") for e in eps)
    gh, gs = (" Blocked by merge gate |", "---|") if gate else ("", "")
    # The heads-up columns only appear for runs with heads-up on (`run --headsup on`).
    hu = any(e.get("headsup") == "on" for e in eps)
    if hu:
        gh, gs = gh + " Heads-up notes delivered | Tokens / task |", gs + "---|---|"
    lines: List[str] = []
    if any(v["mock"] for v in s.values()):
        lines.append("> MOCK RUN (DRY RUN): a scripted mock agent replayed canned edits, with no model and no "
                     "API key. Token counts are estimates (about 4 characters per token). This checks the "
                     "harness and the task set; it is not a YonkBench result.\n")
    lines.append("| Mode | Pairs | Tasks merged | Conflicts hit | Retries | Broken merges | Wall time (s, total / median) | Tokens "
                 "| Flagged by yonk check | Merge errors |" + gh)
    lines.append("|---|---|---|---|---|---|---|---|---|---|" + gs)
    for mode, v in s.items():
        est = "~" if v["mock"] else ""
        tok = ("n/a" if v["tokens_total"] is None
               else f"{est}{v['tokens_total']:,} ({v['tokens_episodes']} episodes)")
        lines.append(
            f"| {mode} | {v['pairs']} | {v['tasks_merged']} / {v['tasks_total']} | {v['conflicts']} | {v['retries']} "
            f"| {v['broken_merges']} | {v['wall_seconds_total']} / {v['wall_seconds_median']} | {tok} "
            f"| {flagged_cell(v)} | {v['merge_errors']} |" + (f" {gate_cell(v)} |" if gate else "")
            + (headsup_cells(v, v["mock"]) if hu else ""))
    lines.append("")
    lines.append("| Pair | Mode | Merged | Conflicts | Retries | Broken merges | Final check | Wall (s) "
                 "| Flagged by yonk check | Merge errors |" + gh)
    lines.append("|---|---|---|---|---|---|---|---|---|---|" + gs)
    for e in sorted(eps, key=lambda e: (e["pair"], VARIANTS.index(variant(e)))):
        fc = {True: "pass", False: "FAIL", None: "none"}[e["final_check_passed"]]
        ev = None
        if hu:
            t = e.get("tokens")
            ev = {"headsup_notes_delivered": e.get("headsup_notes_delivered"),
                  "tokens_per_task": (round((t["input"] + t["output"]) / e["tasks_total"])
                                      if t and e["tasks_total"] else None)}
        lines.append(f"| {e['pair']} | {variant(e)} | {e['tasks_merged']} / {e['tasks_total']} | {e['conflicts']} "
                     f"| {e['retries']} | {e['broken_merges']} | {fc} | {e['wall_seconds']} | {flagged_cell(e)} "
                     f"| {e.get('merge_errors', 0)} |" + (f" {gate_cell(e)} |" if gate else "")
                     + (headsup_cells(ev, bool(e.get("mock") or e.get("dry_run"))) if ev is not None else ""))
    return "\n".join(lines) + "\n"


def expect_mismatches(pairs: List[Pair], eps: List[Dict[str, Any]]) -> List[str]:
    """Where a mock run differs from the pairs' `expect` outcomes. A pair or mode with
    an expectation but no episode is a mismatch too, so a dropped episode is caught."""
    by_key = {(e["pair"], variant(e)): e for e in eps}
    modes = {variant(e) for e in eps}
    out: List[str] = []
    for p in pairs:
        for mode, metrics in (p.expect or {}).items():
            if mode not in modes:
                continue
            ep = by_key.get((p.id, mode))
            if ep is None:
                out.append(f"{p.id} [{mode}]: no episode")
                continue
            for k, want in sorted(metrics.items()):
                if ep.get(k) != want:
                    out.append(f"{p.id} [{mode}]: {k} is {ep.get(k)!r}, expected {want!r}")
    return out


# --------------------------------------------------------------------------- CLI


def target_dirs(root: Path, environ: Optional[Dict[str, str]] = None) -> List[Path]:
    """Where cargo puts builds: `$CARGO_TARGET_DIR` when set (a relative one is
    taken from the current directory, as cargo does), then `root/target`."""
    env = os.environ if environ is None else environ
    dirs: List[Path] = []
    custom = env.get("CARGO_TARGET_DIR")
    if custom:
        dirs.append(Path(os.path.abspath(custom)))
    default = root / "target"
    if not dirs or Path(os.path.abspath(default)) != dirs[0]:
        dirs.append(default)
    return dirs


def find_yonk(
    arg: Optional[str], root: Path = REPO_ROOT, environ: Optional[Dict[str, str]] = None
) -> Optional[str]:
    """The yonk binary to run: `arg` if given, else `$YONK_BIN` when set (None
    when the one used is not a file), else the newest build under `$CARGO_TARGET_DIR` or `root/target` (release
    or debug, by mtime; a tie goes to `$CARGO_TARGET_DIR`, then to release),
    else `yonk` on PATH.

    Newest, not release-first: a release binary left over from an older
    checkout would otherwise shadow the debug build `cargo test` just made, and
    the yonk-mode results would come from stale code. The same holds across the
    two target directories: a build left in `root/target` from before
    `CARGO_TARGET_DIR` was set must not shadow a newer one there.

    `$YONK_BIN` beats discovery so the caller that built yonk (the CI test
    through `cargo test`) decides which binary every episode runs, wherever
    cargo put it.
    """
    env = os.environ if environ is None else environ
    arg = arg or env.get("YONK_BIN") or None
    if arg:
        # Absolute: episodes run yonk from their own repositories, where a relative path
        # would not resolve and every `yonk check` would silently come back empty.
        return os.path.abspath(arg) if Path(arg).is_file() else None
    newest: Optional[Tuple[float, Path]] = None
    for target, profile in (
        (t, p) for t in target_dirs(root, env) for p in ("release", "debug")
    ):
        for name in ("yonk", "yonk.exe"):
            cand = target / profile / name
            try:
                if not cand.is_file():
                    continue
                mtime = cand.stat().st_mtime
            except OSError:
                continue
            if newest is None or mtime > newest[0]:
                newest = (mtime, cand)
    if newest is not None:
        return str(newest[1])
    return shutil.which("yonk")


def resolve_agent(requested: str, environ: Dict[str, str]) -> Tuple[str, str]:
    """The agent to run and why. `auto` picks the first agent whose API key is set
    (ANTHROPIC_API_KEY, then OPENAI_API_KEY), else the offline mock agent."""
    if requested != "auto":
        return requested, f"--agent {requested}"
    for key, agent in KEY_AGENTS:
        if environ.get(key, "").strip():
            return agent, f"{key} is set"
    return "mock", "no ANTHROPIC_API_KEY or OPENAI_API_KEY set: mock run, not a result"


def _exit_on_sigterm() -> Callable[[], None]:
    """Turn SIGTERM (what `timeout` and CI cancels send) into SystemExit so `finally` blocks
    run and temp workdirs are removed; Python's default SIGTERM action skips them. Returns a
    function that restores the old handler. A no-op off the main thread, where signal() fails."""
    if threading.current_thread() is not threading.main_thread():
        return lambda: None

    def on_term(signum: int, _frame: Any) -> None:
        raise SystemExit(128 + signum)

    old = signal.signal(signal.SIGTERM, on_term)
    return lambda: signal.signal(signal.SIGTERM, old)


def cmd_run(args: argparse.Namespace) -> int:
    if args.dry_run and args.agent not in ("auto", "mock", "fake"):
        raise BenchError("--dry-run uses the scripted mock agent; drop --agent")
    agent, why = ("mock", "--dry-run") if args.dry_run else resolve_agent(args.agent, dict(os.environ))
    print(f"yonkbench: agent {agent} ({why})", file=sys.stderr)
    agent_cmd = shlex.split(args.agent_cmd) if args.agent_cmd else None
    if agent_cmd is not None and "{prompt}" not in agent_cmd:
        raise BenchError("--agent-cmd must contain a `{prompt}` argument")
    if agent_cmd is not None and agent in SCRIPTED:
        raise BenchError("--agent-cmd needs a real --agent (claude or codex)")
    modes = args.modes.split(",")
    if any(m not in MODES for m in modes):
        raise BenchError(f"--modes takes a comma list of {', '.join(MODES)}")
    yonk = find_yonk(args.yonk)
    if "yonk" in modes and not yonk:
        raise BenchError("yonk binary not found: build it (cargo build -p yonk), pass --yonk PATH or set YONK_BIN"
                         " (a --yonk or YONK_BIN path must be an existing file)")
    harness = None if agent in SCRIPTED else (args.harness or AGENT_TEMPLATES[agent]["harness"])
    pairs = load_pairs(Path(args.tasks), args.pair, args.kind)
    if not pairs:
        raise BenchError(f"no task pairs in {args.tasks}")
    if agent in SCRIPTED:
        missing = [f"{p.id}/{a.id}" for p in pairs for a in p.agents if not a.scripted]
        if missing:
            raise BenchError(f"no canned edits or fake script for: {', '.join(missing)} (repo tasks need a real "
                             "agent; add --kind cooperbench for a dry run)")
    if args.score_gate and "yonk" not in modes:
        raise BenchError("--score-gate scores the merge-check gate of yonk mode; add yonk to --modes")
    headsups = args.headsup.split(",")
    if any(h not in HEADSUP for h in headsups) or len(set(headsups)) != len(headsups):
        raise BenchError(f"--headsup takes {', '.join(HEADSUP)} or both as a comma list")
    if "on" in headsups and "yonk" not in modes:
        raise BenchError("--headsup on delivers heads-up notes in yonk mode; add yonk to --modes")
    workdir = Path(args.workdir) if args.workdir else Path(tempfile.mkdtemp(prefix="yonkbench-"))
    # A temp workdir holds whole episode repos: remove it on every exit path (an error, Ctrl-C,
    # SIGTERM from a timeout), not only after a clean run, or they pile up in /tmp (yonk-xjqk).
    restore = _exit_on_sigterm()
    try:
        workdir.mkdir(parents=True, exist_ok=True)
        cfg = Config(agent, agent_cmd, harness, yonk, workdir.resolve(), args.max_retries, args.agent_timeout,
                     args.keep, args.score_gate)

        baselines: Dict[str, Baseline] = {}
        if not args.no_baseline:
            baselines = run_baselines(cfg, pairs, args.jobs)
        broken = sorted(pid for pid, b in baselines.items() if not b.passed)
        for pid in broken:
            print(f"yonkbench: {pid}: skipped, its check fails on the pinned commit before any agent works; "
                  "fix the check or drop the pair (or pass --no-baseline)", file=sys.stderr)

        # One yonk episode per --headsup value; git mode has no heads-up.
        variants = [(m, h) for m in modes for h in ([None] if m == "git" else headsups)]
        jobs = [(p, m, h) for p in pairs for m, h in variants if p.id not in broken]
        # Check all on episodes before even a concurrent git agent can spend tokens.
        prepared = {}
        if args.require_hooks:
            for pair, mode, headsup in jobs:
                if headsup == "on":
                    setup = prepare_episode(cfg, pair, mode, headsup)
                    if not setup.hooks:
                        raise BenchError(f"{pair.id}: --require-hooks found no heads-up hooks in agent worktrees")
                    prepared[pair.id] = setup
        skipped = len(broken) * len(variants)
        out = Path(args.out)
        out.parent.mkdir(parents=True, exist_ok=True)
        failed = 0
        written: List[Dict[str, Any]] = []
        with out.open("a") as fh, cf.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
            futs = {pool.submit(run_episode, cfg, p, m, h,
                                prepared=prepared.get(p.id) if h == "on" else None): (p.id, episode_variant(m, h)) for p, m, h in jobs}
            for fut in cf.as_completed(futs):
                pid, mode = futs[fut]
                try:
                    ep = fut.result()
                except (BenchError, OSError, subprocess.SubprocessError) as e:
                    failed += 1
                    print(f"yonkbench: {pid} [{mode}]: {e}", file=sys.stderr)
                    continue
                if p_base := baselines.get(pid):
                    ep["baseline_check_passed"] = p_base.passed
                fh.write(json.dumps(ep, sort_keys=True) + "\n")
                fh.flush()
                written.append(ep)
                print(f"{pid} [{mode}]: merged {ep['tasks_merged']}/{ep['tasks_total']}, conflicts {ep['conflicts']}, "
                      f"retries {ep['retries']}, broken {ep['broken_merges']}, {ep['wall_seconds']}s"
                      + "".join(f"; {t['id']}: {t['status']}" + (f" ({t['error'][:200]})" if t["error"] else "")
                                for t in ep["tasks"] if t["status"] in ("agent_error", "merge_error", "no_changes"))
                      + (f"; heads-up notes delivered {ep['headsup_notes_delivered']}"
                         if ep["headsup"] == "on" else ""),
                      file=sys.stderr)
                if ep["headsup"] == "on" and ep["headsup_hooks"] == 0:
                    print(f"yonkbench: {pid} [{mode}]: warning: `yonk init --agent` installed no heads-up hooks "
                          "(this yonk predates them), so no note can reach the agent", file=sys.stderr)
    finally:
        restore()
        if not args.keep and not args.workdir:
            shutil.rmtree(workdir, ignore_errors=True)
    print(f"yonkbench: {len(jobs) - failed}/{len(jobs) + skipped} episodes written to {out}", file=sys.stderr)
    if args.check_expect:
        if agent not in SCRIPTED:
            raise BenchError("--check-expect compares a mock run with the pairs' `expect`; real runs vary")
        bad = expect_mismatches(pairs, written)
        for b in bad:
            print(f"yonkbench: expect: {b}", file=sys.stderr)
        if bad:
            return 1
        print(f"yonkbench: all {len(jobs)} episodes match the pairs' expected outcomes", file=sys.stderr)
    return 1 if failed or skipped else 0


def cmd_baseline(args: argparse.Namespace) -> int:
    pairs = [p for p in load_pairs(Path(args.tasks), args.pair) if needs_baseline(p)]
    if not pairs:
        raise BenchError(f"no pinned repo tasks with a check in {args.tasks}")
    workdir = Path(args.workdir) if args.workdir else Path(tempfile.mkdtemp(prefix="yonkbench-baseline-"))
    restore = _exit_on_sigterm()
    try:
        workdir.mkdir(parents=True, exist_ok=True)
        cfg = Config("mock", None, None, None, workdir.resolve(), 0, args.timeout, args.keep)
        baselines = run_baselines(cfg, pairs, args.jobs)
    finally:
        restore()
        if not args.keep and not args.workdir:
            shutil.rmtree(workdir, ignore_errors=True)
    bad = sorted(pid for pid, b in baselines.items() if not b.passed)
    for p in pairs:
        b = baselines[p.id]
        print(f"{p.id}: {'pass' if b.passed else 'FAIL'} ({b.seconds:.1f}s) {p.repo['rev']} `{p.check}`")  # type: ignore[index]
    print(f"{len(pairs) - len(bad)}/{len(pairs)} pinned repo tasks pass their check before any agent works")
    return 1 if bad else 0


def cmd_report(args: argparse.Namespace) -> int:
    eps = load_results([Path(p) for p in args.results])
    if args.json:
        print(json.dumps(summarize(eps), indent=2, sort_keys=True))
    else:
        sys.stdout.write(render_report(eps))
    return 0


def cmd_validate(args: argparse.Namespace) -> int:
    pairs = load_pairs(Path(args.tasks), kind=args.kind)
    for p in pairs:
        mocks = sum(a.scripted for a in p.agents)
        print(f"{p.id}: {p.kind}, {p.language or '?'}, {p.category or 'uncategorized'}, {len(p.agents)} agents, "
              f"{mocks} scripted, check: {p.check or 'none'}")
    print(f"{len(pairs)} pairs OK")
    return 0


def main(argv: Optional[List[str]] = None) -> int:
    ap = argparse.ArgumentParser(prog="yonkbench", description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)

    r = sub.add_parser("run", help="run task pairs with git and with yonk; append episodes to --out")
    r.add_argument("--tasks", default=str(DEFAULT_TASKS), help="directory of task pairs")
    r.add_argument("--pair", action="append", help="run only this pair (repeatable)")
    r.add_argument("--agent", choices=["auto", "mock", "fake", *AGENT_TEMPLATES], default="auto",
                   help="auto (default): claude if ANTHROPIC_API_KEY is set, codex if OPENAI_API_KEY is "
                        "set, else mock; mock (alias fake) = scripted offline agent replaying canned edits")
    r.add_argument("--dry-run", action="store_true", help="same as --agent mock: offline self-test, not a result")
    r.add_argument("--kind", choices=KINDS, help="run only pairs of this kind")
    r.add_argument("--agent-cmd", help="replace the agent command template; must contain {prompt}")
    r.add_argument("--harness", help="harness for `yonk init --agent --harness` (default: the agent's)")
    r.add_argument("--modes", default="git,yonk", help="comma list of modes (default git,yonk)")
    r.add_argument("--yonk", help="path to the yonk binary (default: $YONK_BIN, else the newest release or debug build under $CARGO_TARGET_DIR or target/, else PATH)")
    r.add_argument("--out", default="yonkbench-results.jsonl", help="results file (JSON lines, appended)")
    r.add_argument("--workdir", help="where episodes run (default: a temp dir)")
    r.add_argument("--jobs", type=int, default=1, help="episodes to run at once")
    r.add_argument("--max-retries", type=int, default=2, help="retries per task after a conflicted merge")
    r.add_argument("--agent-timeout", type=float, default=1800.0, help="seconds per agent attempt and per check")
    r.add_argument("--keep", action="store_true", help="keep episode repositories and logs")
    r.add_argument("--check-expect", action="store_true",
                   help="mock runs only: exit 1 unless every episode matches its pair's `expect`")
    r.add_argument("--no-baseline", action="store_true",
                   help="do not run pinned repo tasks' checks on their pinned commit first (and do not skip "
                        "the tasks whose check fails there)")
    r.add_argument("--require-hooks", action="store_true",
                   help="abort before starting agents if a heads-up on episode lacks installed hooks")
    r.add_argument("--headsup", default="off",
                   help="yonk mode: on = heads-up notes reach the agents (the hooks `yonk init --agent` installs; "
                        "the harness plays them for the mock agent), off (default) = every other hook but those; "
                        "`off,on` runs both")
    r.add_argument("--score-gate", action="store_true",
                   help="yonk mode: try each clean merge with the merge-check gate on and report the merges it "
                        "blocks as a separate metric (the merge still lands, so other metrics do not change)")
    r.set_defaults(fn=cmd_run)

    b = sub.add_parser("baseline", help="run each pinned repo task's check once on its pinned commit")
    b.add_argument("--tasks", default=str(TASKSET), help="directory of task pairs (default: the task set)")
    b.add_argument("--pair", action="append", help="only this pair (repeatable)")
    b.add_argument("--jobs", type=int, default=1, help="checks to run at once")
    b.add_argument("--timeout", type=float, default=1800.0, help="seconds per check")
    b.add_argument("--workdir", help="where the pinned commits are checked out (default: a temp dir)")
    b.add_argument("--keep", action="store_true", help="keep the checked-out pinned commits")
    b.set_defaults(fn=cmd_baseline)

    rep = sub.add_parser("report", help="summarize results files as markdown (or --json)")
    rep.add_argument("results", nargs="+")
    rep.add_argument("--json", action="store_true")
    rep.set_defaults(fn=cmd_report)

    v = sub.add_parser("validate", help="check the task-pair files")
    v.add_argument("--tasks", default=str(DEFAULT_TASKS))
    v.add_argument("--kind", choices=KINDS, help="only pairs of this kind")
    v.set_defaults(fn=cmd_validate)

    args = ap.parse_args(argv)
    try:
        return args.fn(args)
    except BenchError as e:
        print(f"yonkbench: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
