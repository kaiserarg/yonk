#!/usr/bin/env python3
"""Seeded-bug benchmark (bead yonk-z9wn5.10): how many failing tests does
`yonk verify` leave out, next to pytest-astgraph on the same bugs?

For each repo in `mutants.toml`, seed one small bug at a time in non-test
code (a flipped comparison, `+` for `-`, a negated condition, a changed
returned constant), in an order fixed by the seed. Run the full suite once
to learn which tests fail, then ask each tool what it would run and count
the failing tests it leaves out. The selections themselves are never run:
the time a tool skips is the clean run's seconds of the tests it leaves out.

A *failing unit* is a failing test (node id), or a test file that no longer
collects. Bugs that fail nothing are passed over, and so are ones that hang
or crash pytest (counted by reason), until `bugs` of them are detected.

    python3 -I bench/verify/mutants.py [--config FILE] [--only NAME,..]
        [--bugs N] [--workers N] [--work DIR] [--yonk PATH] [--out FILE]
    python3 -I bench/verify/mutants.py --render bench/verify/mutants-py.json

Results are merged into --out as each repo finishes, and a finished repo is
not run again. The clean runs that give the test times run alone; bugs are
then tried in --workers clones at once, and used in seed order whatever
order they finish in.
"""

from __future__ import annotations

import argparse
import ast
import io
import json
import os
import queue
import random
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import tokenize
import tomllib
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run  # noqa: E402

HERE = Path(__file__).resolve().parent
MIN_TIMEOUT = 120
CLEAN_RUNS = 3
# More clean runs, as many at once as bugs are tried: a test that fails in any
# is left out of the whole repo. One rerun per failure is not enough. A race in
# rich fails 30% of the time, so it often failed with a bug and then passed.
STABILITY_RUNS = 20
MAX_CLEAN_FAILURES = 0.05
# Per process, so that three runaway bugs at once still fit in 16 GB.
MEMORY_KB = 4 * 1024 * 1024
TOOLS = [("yonk", "Yonk"), ("astgraph", "pytest-astgraph")]
BEGIN, END = "<!-- table:begin -->", "<!-- table:end -->"


# ---------------------------------------------------------------------------
# Seeding bugs.

COMPARE = {
    ast.Eq: ("==", "!="), ast.NotEq: ("!=", "=="),
    ast.Lt: ("<", ">="), ast.GtE: (">=", "<"),
    ast.Gt: (">", "<="), ast.LtE: ("<=", ">"),
    ast.Is: ("is", "is not"), ast.IsNot: ("is not", "is"),
    ast.In: ("in", "not in"), ast.NotIn: ("not in", "in"),
}
ARITH = {ast.Add: ("+", "-"), ast.Sub: ("-", "+")}


def _named(node: ast.AST, name: str) -> bool:
    return (isinstance(node, ast.Name) and node.id == name) or (isinstance(node, ast.Attribute) and node.attr == name)


def _is_main(node: ast.AST) -> bool:
    return isinstance(node, ast.Compare) and _named(node.left, "__name__")


def _changed_constant(value) -> str | None:
    if isinstance(value, bool):
        return repr(not value)
    if isinstance(value, (int, float)):
        return repr(value + 1)
    if isinstance(value, str):
        return '""' if value else '"x"'
    return None


def sites(src: bytes) -> list[dict]:
    """Every place in `src` a bug can go: byte range, kind and new text."""
    tree = ast.parse(src)
    lines = src.splitlines(keepends=True)
    starts = [0]
    for line in lines:
        starts.append(starts[-1] + len(line))
    # `ast` counts columns in UTF-8 bytes, `tokenize` in characters.
    tokens = []
    for t in tokenize.tokenize(io.BytesIO(src).readline):
        if t.type in (tokenize.OP, tokenize.NAME):
            row, col = t.start
            begin = starts[row - 1] + len(lines[row - 1].decode()[:col].encode())
            tokens.append((begin, begin + len(t.string.encode()), t.string))

    def begin(node):
        return starts[node.lineno - 1] + node.col_offset

    def end(node):
        return starts[node.end_lineno - 1] + node.end_col_offset

    found = []

    def add(kind, node, a, b, new):
        found.append({"line": node.lineno, "kind": kind, "start": a, "end": b, "new": new})

    def operator(kind, node, left, right, old, new):
        words = old.split()
        between = [t for t in tokens if t[0] >= end(left) and t[1] <= begin(right)]
        for i in range(len(between) - len(words) + 1):
            if [t[2] for t in between[i : i + len(words)]] == words:
                add(kind, node, between[i][0], between[i + len(words) - 1][1], new)
                return

    def visit(node):
        if isinstance(node, ast.If) and (_named(node.test, "TYPE_CHECKING") or _is_main(node.test)):
            for child in node.orelse:  # the body never runs under the tests
                visit(child)
            return
        if isinstance(node, ast.Compare) and len(node.ops) == 1:
            operator("compare", node, node.left, node.comparators[0], *COMPARE[type(node.ops[0])])
        elif isinstance(node, ast.BinOp) and type(node.op) in ARITH:
            operator("arithmetic", node, node.left, node.right, *ARITH[type(node.op)])
        elif isinstance(node, ast.AugAssign) and type(node.op) in ARITH:
            old, new = ARITH[type(node.op)]
            operator("arithmetic", node, node.target, node.value, old + "=", new + "=")
        elif isinstance(node, ast.Return) and isinstance(node.value, ast.Constant):
            new = _changed_constant(node.value.value)
            if new is not None:
                add("constant", node, begin(node.value), end(node.value), new)
        elif isinstance(node, (ast.If, ast.While, ast.IfExp)):
            # A lone comparison is already flipped above: the same bug.
            if not (isinstance(node.test, ast.Compare) and len(node.test.ops) == 1):
                a, b = begin(node.test), end(node.test)
                add("condition", node.test, a, b, f"not ({src[a:b].decode()})")
        for child in ast.iter_child_nodes(node):
            visit(child)

    visit(tree)
    return found


def apply_site(src: bytes, site: dict) -> bytes | None:
    """`src` with the bug in, or None when that is not a change in valid code."""
    out = src[: site["start"]] + site["new"].encode() + src[site["end"] :]
    try:
        if ast.dump(ast.parse(out)) == ast.dump(ast.parse(src)):
            return None
    except (SyntaxError, ValueError):
        return None
    return out


def ordered_sites(clone: Path, package: str, seed: int, name: str) -> list[dict]:
    files = run.git(clone, "ls-files", "-z", "--", package).split("\0")
    out = []
    for f in sorted(f for f in files if f.endswith(".py") and not run.is_test_path(f)):
        out += [{"file": f, **s} for s in sites((clone / f).read_bytes())]
    out.sort(key=lambda s: (s["file"], s["start"], s["end"], s["kind"]))
    random.Random(f"{seed}:{name}").shuffle(out)
    return out


def excerpt(src: bytes, start: int, end: int) -> str:
    """The whole source lines around a byte range, on one line."""
    a = src.rfind(b"\n", 0, start) + 1
    b = src.find(b"\n", end)
    text = " ".join(src[a : len(src) if b < 0 else b].decode(errors="replace").split())
    return text if len(text) <= 200 else text[:200] + "..."


# ---------------------------------------------------------------------------
# Running pytest.

# Loaded with `-p`; reports what pytest collected, kept and ran as JSON.
RECORDER = '''
import json, os
import pytest

DATA = {"collected": [], "selected": [], "errors": [], "failed": [], "seconds": {}, "astgraph": None}


@pytest.hookimpl(wrapper=True, tryfirst=True)
def pytest_collection_modifyitems(session, config, items):
    DATA["collected"] = [i.nodeid for i in items]
    result = yield
    keep = os.environ.get("MUTANTS_KEEP")
    if keep:
        with open(keep) as f:
            ids = set(json.load(f))
        items[:] = [i for i in items if i.nodeid in ids]
    DATA["selected"] = [i.nodeid for i in items]
    plugin = config.pluginmanager.get_plugin("_pytest_astgraph_session")
    if plugin is not None:
        r = plugin.result
        DATA["astgraph"] = {
            "fallback": r.fallback_triggered,
            "reason": r.fallback_reason,
            "files": sorted(r.selected_files),
        }
    return result


def pytest_collectreport(report):
    if report.failed:
        DATA["errors"].append(report.nodeid.split("::")[0])


def pytest_runtest_logreport(report):
    if report.failed and report.nodeid not in DATA["failed"]:
        DATA["failed"].append(report.nodeid)
    if type(report) is pytest.TestReport:  # a subtest's time is in its test's
        DATA["seconds"][report.nodeid] = DATA["seconds"].get(report.nodeid, 0) + report.duration


@pytest.hookimpl(trylast=True)
def pytest_sessionfinish(session):
    out = os.environ["MUTANTS_REPORT"]
    with open(out + ".tmp", "w") as f:
        json.dump(DATA, f)
    os.replace(out + ".tmp", out)
'''


class Clone(run.Repo):
    """One clone with its own venv, temporary directory and recorder."""

    def __init__(self, cfg: dict, work: Path, yonk: str):
        super().__init__(cfg, work, yonk)
        self.timeout = MIN_TIMEOUT

    def env(self) -> dict:
        env = super().env()
        env["PYTHONPATH"] = os.pathsep.join(p for p in [str(self.dir / "plugin"), env.get("PYTHONPATH")] if p)
        if (self.dir / "tmp").is_dir():  # not yet during setup
            env["TMPDIR"] = str(self.dir / "tmp")
        env["UV_PYTHON"] = str(self.dir / "venv" / "bin" / "python")
        env["YONK_NO_DAEMON"] = "1"
        return env

    def prepare(self, depth: int = 1) -> str:
        if self.dir.exists():
            shutil.rmtree(self.dir)
        head = super().prepare(depth)
        (self.dir / "tmp").mkdir()
        (self.dir / "plugin").mkdir()
        (self.dir / "plugin" / "mutants_recorder.py").write_text(RECORDER)
        self.head = head
        return head

    def clean(self):
        self.reset(self.head)

    def seed(self, site: dict) -> bool:
        """Put the clone in the state "clean plus this bug"."""
        self.clean()
        path = self.clone / site["file"]
        out = apply_site(path.read_bytes(), site)
        if out is None:
            return False
        path.write_bytes(out)
        return True


def pytest_run(repo: Clone, keep: list[str] | None = None, extra: tuple = (), timeout: float | None = None) -> dict:
    """Run pytest in the clone as it stands. `status` is "ok" when it ran to
    the end (tests may have failed) and `report` is the recorder's; anything
    else says why the run can't be used."""
    # A stale .pyc with the same second and size would hide a bug.
    for cache in list(repo.clone.rglob("__pycache__")):
        shutil.rmtree(cache, ignore_errors=True)
    report, log, keep_file = (repo.dir / n for n in ("report.json", "pytest.log", "keep.json"))
    report.unlink(missing_ok=True)
    env = {**repo.env(), "MUTANTS_REPORT": str(report)}
    if keep is not None:
        keep_file.write_text(json.dumps(keep))
        env["MUTANTS_KEEP"] = str(keep_file)
    # No test paths: rich has a tests/pytest.ini, which would move the root.
    cmd = shlex.split(repo.cfg.get("pytest", "pytest"))
    cmd += ["-q", "--continue-on-collection-errors", "-p", "mutants_recorder", *extra]
    limit = ["bash", "-c", f'ulimit -v {MEMORY_KB}; exec "$@"', "pytest-run"]
    start = time.monotonic()
    with open(log, "wb") as out:
        p = subprocess.Popen(limit + cmd, cwd=repo.clone, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=out, start_new_session=True)
        try:
            code = p.wait(timeout=timeout or repo.timeout)
        except subprocess.TimeoutExpired:
            code = None
        finally:
            try:  # the servers and shells a suite can leave behind, too
                os.killpg(p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            p.wait()
    result = {"seconds": round(time.monotonic() - start, 3), "report": None}
    if code is None:
        return {**result, "status": "timeout"}
    if not report.is_file():
        return {**result, "status": "no report from pytest"}
    if code not in (0, 1, 5):  # interrupted or an internal error: not every test ran
        return {**result, "status": f"pytest exit {code}"}
    return {**result, "status": "ok", "report": json.loads(report.read_text())}


def failing_units(report: dict) -> list[str]:
    return sorted(set(report["failed"]) | set(report["errors"]))


def unit_file(unit: str) -> str:
    return unit.split("::")[0]


# ---------------------------------------------------------------------------
# Selectors: each looks at the clone with the bug in and says what it runs.


@dataclass
class Selection:
    mode: str
    reason: str | None
    covers: Callable[[str], bool]


def select_yonk(repo: Clone) -> Selection:
    p = subprocess.run([repo.yonk, "verify", "--base", "HEAD", "--json"], cwd=repo.clone, env=repo.env(), capture_output=True, text=True, timeout=MIN_TIMEOUT)
    if p.returncode != 0:
        raise RuntimeError(f"yonk verify exit {p.returncode}: {p.stderr.strip()[-300:]}")
    try:
        plan = json.loads(p.stdout)
        mode, reason = plan["mode"], plan.get("reason")
        files = {t["path"] for t in plan["tests"]}
    except (ValueError, KeyError, TypeError) as e:
        raise RuntimeError(f"yonk verify --json: unreadable output ({e!r})") from e
    if mode == "full":
        return Selection(mode, reason, lambda unit: True)
    if mode == "none":
        return Selection(mode, reason, lambda unit: False)
    if mode != "selected":
        raise RuntimeError(f"yonk verify --json: unknown mode {mode!r}")
    return Selection(mode, reason, lambda unit: unit_file(unit) in files)


def select_astgraph(repo: Clone) -> Selection:
    r = pytest_run(repo, extra=("--collect-only", "--astgraph-diff", "HEAD"))
    if r["status"] != "ok":
        raise RuntimeError(f"pytest-astgraph: {r['status']}")
    result = r["report"]["astgraph"]
    if result is None:  # nothing was deselected, which would look like full recall
        raise RuntimeError("pytest-astgraph did not run")
    if result["fallback"]:
        return Selection("full", result["reason"], lambda unit: True)
    known, kept, files = set(r["report"]["collected"]), set(r["report"]["selected"]), set(result["files"])
    # A file that doesn't collect, and a test the bug renamed, have no item.
    return Selection("selected" if kept or files else "none", None, lambda u: u in kept if u in known else unit_file(u) in files)


SELECTORS = {"yonk": select_yonk, "astgraph": select_astgraph}


# ---------------------------------------------------------------------------
# One repo.


def clean_baseline(repo: Clone) -> dict:
    """Test times, and the tests that fail without any bug."""
    seconds, bad, unstable_files = {}, set(), set()
    slowest = 0.0
    for i in range(CLEAN_RUNS):
        repo.clean()
        r = pytest_run(repo, timeout=run.DEFAULT_TIMEOUT)
        if r["status"] != "ok":
            raise RuntimeError(f"clean run: {r['status']}")
        if i == 0:
            seconds = {k: round(v, 6) for k, v in r["report"]["seconds"].items()}
            if not seconds:
                raise RuntimeError("clean run: no tests")
        slowest = max(slowest, r["seconds"])
        bad |= set(r["report"]["failed"])
        unstable_files |= set(r["report"]["errors"])
    if len(bad) > MAX_CLEAN_FAILURES * len(seconds) or unstable_files:
        raise RuntimeError(f"clean run: {len(bad)} of {len(seconds)} tests fail, {len(unstable_files)} files don't collect")
    return {"seconds": seconds, "excluded": sorted(bad), "suite_seconds": slowest}


def unstable_tests(clones: list[Clone], pool: ThreadPoolExecutor, baseline: dict) -> dict[str, int]:
    """Tests that fail in STABILITY_RUNS clean runs under the load bugs are
    tried at, with how often. Knows nothing of bugs or tools."""

    def runs(i: int) -> Counter:
        counts: Counter = Counter()
        for _ in range(i, STABILITY_RUNS, len(clones)):
            clones[i].clean()
            r = pytest_run(clones[i])
            if r["status"] != "ok":
                raise RuntimeError(f"clean run: {r['status']}")
            counts.update(failing_units(r["report"]))
        return counts

    counts = sum(pool.map(runs, range(len(clones))), Counter())
    if len(counts) > MAX_CLEAN_FAILURES * len(baseline["seconds"]):
        raise RuntimeError(f"clean run: {len(counts)} tests fail in {STABILITY_RUNS} runs")
    return dict(sorted(counts.items()))


def try_site(repo: Clone, site: dict, baseline: dict, selectors: dict) -> dict:
    """Seed one bug. `result` is `detected` (with the comparison),
    `survived`, `flaky`, `invalid` or `discarded` (with a `reason`)."""
    if not repo.seed(site):
        return {"result": "invalid"}
    full = pytest_run(repo)
    if full["status"] != "ok":
        return {"result": "discarded", "reason": full["status"]}
    if any(not e.endswith(".py") for e in full["report"]["errors"]):
        return {"result": "discarded", "reason": "a conftest.py no longer loads"}
    units = [u for u in failing_units(full["report"]) if u not in set(baseline["excluded"])]
    if not units:
        return {"result": "survived"}

    repo.clean()
    again = pytest_run(repo, keep=units)
    if again["status"] != "ok":
        return {"result": "discarded", "reason": f"rerun on the clean tree: {again['status']}"}
    flaky = sorted(set(units) & set(failing_units(again["report"])))
    absent = [u for u in units if "::" in u and u not in again["report"]["seconds"]]
    units = [u for u in units if u not in flaky]
    if not units:
        return {"result": "flaky"}

    tools = {}
    for name, select in selectors.items():
        repo.seed(site)  # again each time: the suite may leave files behind
        start = time.monotonic()
        chosen = select(repo)
        tools[name] = {
            "mode": chosen.mode,
            "reason": chosen.reason,
            "seconds": round(time.monotonic() - start, 3),
            "skipped_seconds": round(sum(s for t, s in baseline["seconds"].items() if not chosen.covers(t)), 4),
            "missed": [u for u in units if not chosen.covers(u)],
        }
    out = {
        "result": "detected",
        "failing": len(units),
        "failing_by_file": dict(sorted(Counter(map(unit_file, units)).items())),
        "flaky": flaky,
        "not_on_clean_tree": absent,
        "tools": tools,
    }
    missed = sorted({u for t in tools.values() for u in t["missed"]})
    if missed:
        # Does it fail without the rest of the suite? A hint for the cause;
        # it changes no count.
        repo.seed(site)
        alone = pytest_run(repo, keep=missed)
        failed = set(failing_units(alone["report"])) if alone["report"] else set()
        out["fails_alone"] = {u: u in failed for u in missed} if alone["report"] else alone["status"]
    return out


def run_repo(cfg: dict, opts: dict, selectors: dict, work: Path, yonk: str, workers: int = 1, keep: bool = False) -> dict:
    name = cfg["name"]
    out = {"name": name, "url": cfg.get("url") or cfg.get("path"), "head": cfg.get("head"), "seed": opts["seed"], "wanted": opts["bugs"]}
    clones = [Clone(cfg, work / f"w{i}", yonk) for i in range(workers)]
    pool = ThreadPoolExecutor(workers)
    try:
        first = clones[0]
        out["head"] = first.prepare()
        local = {**{k: v for k, v in cfg.items() if k != "url"}, "path": str(first.clone), "head": out["head"]}
        for c in clones[1:]:
            c.cfg = local
        list(pool.map(lambda c: c.prepare(), clones[1:]))
        if cfg.get("setup"):
            frozen = run.sh(["uv", "pip", "freeze", "-q"], cwd=first.clone, env=first.env()).stdout.split("\n")
            out["packages"] = [p for p in frozen if p and not p.startswith("-e ")]
            out["python"] = run.sh([first.env()["UV_PYTHON"], "--version"], cwd=first.clone).stdout.strip()
            if f"pytest-astgraph=={opts['astgraph']}" not in out["packages"]:
                raise RuntimeError(f"pytest-astgraph {opts['astgraph']} is not installed")
        baseline = clean_baseline(first)
        for c in clones:
            c.timeout = max(MIN_TIMEOUT, 5 * baseline["suite_seconds"])
        unstable = unstable_tests(clones, pool, baseline)
        baseline["excluded"] = sorted({*baseline["excluded"], *unstable})
        out["clean"] = {
            "tests": len(baseline["seconds"]),
            "seconds": round(sum(baseline["seconds"].values()), 4),
            "excluded": baseline["excluded"],
            "stability_runs": STABILITY_RUNS,
            "stability_failures": unstable,
        }
        todo = ordered_sites(first.clone, cfg["package"], opts["seed"], name)
        out["sites"] = len(todo)
        todo = todo[: opts["max_tries"]]
        source = {s["file"]: (first.clone / s["file"]).read_bytes() for s in todo}

        free: queue.Queue = queue.Queue()
        for c in clones:
            free.put(c)

        def attempt(site):
            c = free.get()
            try:
                return try_site(c, site, baseline, selectors)
            finally:
                free.put(c)

        futures, bugs, counts = {}, [], Counter()
        for i, site in enumerate(todo):
            if len(bugs) == opts["bugs"]:
                break
            for j in range(i, min(i + workers, len(todo))):
                if j not in futures:
                    futures[j] = pool.submit(attempt, todo[j])
            r = futures[i].result()
            result = r.pop("result")
            counts[result if result != "discarded" else f"discarded: {r['reason']}"] += 1
            if result == "detected":
                src = source[site["file"]]
                after = apply_site(src, site)
                bugs.append({
                    "id": f"{name}-{len(bugs) + 1:02}",
                    "file": site["file"], "line": site["line"], "kind": site["kind"],
                    "before": excerpt(src, site["start"], site["end"]),
                    "after": excerpt(after, site["start"], site["start"] + len(site["new"].encode())),
                    **r,
                })
            note = result
            if result == "detected":
                note = f"{r['failing']} failing; " + ", ".join(f"{k} {t['mode']} missed {len(t['missed'])}" for k, t in r["tools"].items())
            print(f"  [{name} {len(bugs)}/{opts['bugs']}, try {i + 1}] {site['file']}:{site['line']} {site['kind']}: {note}", file=sys.stderr, flush=True)
        out["tried"] = sum(counts.values())
        out["outcomes"] = dict(sorted(counts.items()))
        out["bugs"] = bugs
        if not bugs:
            out["error"] = "no bug made a test fail"
    except (RuntimeError, OSError, subprocess.SubprocessError, KeyError, ValueError) as e:
        out["error"] = str(e)[:500]
    finally:
        pool.shutdown(wait=True, cancel_futures=True)
        if not keep:
            for c in clones:
                shutil.rmtree(c.dir, ignore_errors=True)
    return out


# ---------------------------------------------------------------------------
# Results.


def tool_totals(repos: list[dict], tool: str) -> dict:
    bugs = [(b, r["clean"]["seconds"]) for r in repos for b in r["bugs"]]
    failing = sum(b["failing"] for b, _ in bugs)
    missed = sum(len(b["tools"][tool]["missed"]) for b, _ in bugs)
    skipped, clean = sum(b["tools"][tool]["skipped_seconds"] for b, _ in bugs), sum(s for _, s in bugs)
    return {"caught": failing - missed, "missed": missed, "skipped": skipped / clean if clean else 0.0}


def table(result: dict) -> str:
    """The report's table, from the saved JSON alone. Every repo of the
    config has a row; one without a result says why."""
    head = "| Repo (commit) | Bugs | Failing tests |"
    rule = "|---|---:|---:|"
    for _, label in TOOLS:
        head += f" {label}: caught | missed | test time skipped |"
        rule += "---:|---:|---:|"
    rows = [head, rule]

    def row(label, repos):
        bugs = [b for r in repos for b in r["bugs"]]
        cells = [label, str(len(bugs)), f"{sum(b['failing'] for b in bugs):,}"]
        for tool, _ in TOOLS:
            t = tool_totals(repos, tool)
            cells += [f"{t['caught']:,}", f"{t['missed']:,}", f"{100 * t['skipped']:.1f}%"]
        return "| " + " | ".join(cells) + " |"

    by_name = {r["name"]: r for r in result["repos"]}
    done = []
    for name in result["expected"]:
        r = by_name.get(name, {"error": "not run"})
        if r.get("error"):
            rows.append(f"| {name} | none: {r['error']} |" + " |" * (1 + 3 * len(TOOLS)))
            continue
        done.append(r)
        rows.append(row(f"{name} (`{r['head'][:10]}`)", [r]))
    if done:
        rows.append(row("**Total**", done))
    return "\n".join(rows) + "\n"


def save(path: Path, result: dict):
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(result, indent=1) + "\n")
    os.replace(tmp, path)


def load(path: Path) -> dict:
    return json.loads(path.read_text()) if path.is_file() else {"repos": []}


def finished(r: dict, cfg: dict, opts: dict) -> bool:
    same = (r.get("head"), r.get("seed"), r.get("wanted")) == (cfg.get("head"), opts["seed"], opts["bugs"])
    return same and not r.get("error") and r["clean"].get("stability_runs") == STABILITY_RUNS


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--config", type=Path, default=HERE / "mutants.toml")
    ap.add_argument("--only", default="")
    ap.add_argument("--bugs", type=int, default=0, help="bugs per repo (default: the config's)")
    ap.add_argument("--workers", type=int, default=3)
    ap.add_argument("--work", type=Path, default=Path(tempfile.gettempdir()) / "yonk-mutants")
    ap.add_argument("--yonk", default=os.environ.get("YONK_BIN", ""))
    ap.add_argument("--out", type=Path, default=HERE / "mutants-py.json")
    ap.add_argument("--keep", action="store_true", help="keep clones under --work")
    ap.add_argument("--render", type=Path, help="print the table of a results JSON and exit")
    args = ap.parse_args(argv)
    if args.render:
        sys.stdout.write(table(json.loads(args.render.read_text())))
        return 0

    yonk = args.yonk
    if not yonk:
        run.sh(["cargo", "build", "--release", "-p", "yonk", "--locked"], cwd=run.ROOT)
        yonk = str(run.ROOT / "target" / "release" / "yonk")
    yonk = str(Path(yonk).resolve())
    cfg = tomllib.loads(args.config.read_text())
    opts = {k: cfg[k] for k in ("seed", "bugs", "max_tries", "astgraph")}
    opts["bugs"] = args.bugs or opts["bugs"]
    only = {n for n in args.only.split(",") if n}
    commit = run.git(run.ROOT, "rev-parse", "HEAD", check=False).strip()
    failed = False
    for r in cfg["repo"]:
        if only and r["name"] not in only:
            continue
        old = next((x for x in load(args.out)["repos"] if x["name"] == r["name"]), None)
        if old and finished(old, r, opts):
            print(f"== {r['name']}: already in {args.out}", file=sys.stderr)
            continue
        print(f"== {r['name']}", file=sys.stderr, flush=True)
        rec = run_repo(r, opts, SELECTORS, args.work.resolve(), yonk, args.workers, args.keep)
        rec.update(yonk=run.yonk_version(yonk), yonk_commit=commit, astgraph=opts["astgraph"])
        failed |= bool(rec.get("error"))
        result = load(args.out)
        result["expected"] = [x["name"] for x in cfg["repo"]]
        result["repos"] = [x for x in result["repos"] if x["name"] != r["name"]] + [rec]
        result["repos"].sort(key=lambda x: result["expected"].index(x["name"]))
        save(args.out, result)
    if args.out.is_file():
        print(table(load(args.out)), file=sys.stderr)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
