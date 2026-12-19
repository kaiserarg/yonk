#!/usr/bin/env python3
"""Verify benchmark (bead yonk-85m.6): the full test suite against `yonk verify`.

For each repo in a config (default `bench/verify/repos.toml`), take recent
first-parent commits that change source code and replay each one as a case:

* kind `revert` (default): the base is commit C, and the working tree puts
  C's non-test source files back to C^ while keeping C's tests. That is a
  real regression from history: the code a commit fixed or added, undone,
  with the tests that commit wrote for it in place.
* kind `commit`: the base is C^ and the working tree is C, as `git diff
  C^ C` applied on top: the commit as an agent would hand it to verify.

A repo's `build` commands (if any) run after checking out the base and
again after applying the working tree, untimed, so build output that tests
read (remeda's `dist/`) belongs to the tree under test. Each case runs the
full suite at the base (a red base skips the case, so a
failure is the diff's fault), then on the working tree runs the full suite
and `yonk verify --base <base>` (selection and run, wall clock), and records
the selection with `yonk verify --base <base> --json`. A case is *broken*
when the full suite fails on the working tree; verify *caught* it when its
run fails too and *missed* it otherwise. For pytest and go test the failing
test files (pytest) or packages (go) of the full run are compared with the
selection as well (`missed_units`); for Vitest and Jest, the failing test
files of the full run's JSON report.

A full suite that fails is run once more before it counts. A failure that
does not repeat is a flake: the case counts as *flaky*, not broken (the
record keeps the first failure, its time and failing units, under `flaky`).
A failure that repeats is broken, and its failing units are the ones that
failed both times. The base run gets the same retry, so a flake there does
not skip a case, and so does the `yonk verify` run: a verify failure that
passes on the rerun is a flake (kept under `verify_flaky`) and counts as a
pass, so it is not a verify-only failure (nor, on a broken case, a catch).
The table's Flaky column counts both kinds (`flaky` plus `verify_flaky` in
the summary).

The G3 speed number (bead yonk-e9tv) is the pooled wall-clock ratio over
every case that ran, in every repo: sum of full-suite seconds divided by
sum of `yonk verify` seconds (`speedup` in the summary, the Speedup column
of the table; the Total row is the gate number). Sub-second suites such as
uuid, where `go test` build time dominates both sides, count like any other
suite: they are not dropped and not reweighted. Pooling already weights each
case by the seconds it costs, which is what an agent waiting on verify
feels, so a 4 s suite cannot move the total much either way; dropping suites
below a threshold would pick cases after seeing the numbers, and a mean of
per-repo ratios would give a 4 s suite the same say as a 300 s one. They
count fully for correctness (missed failures) as well.

    python3 -I bench/verify/run.py [--config FILE] [--only NAME,..]
        [--cases N] [--kind revert|commit] [--work DIR] [--yonk PATH]
        [--out FILE] [--markdown FILE] [--keep]
    python3 -I bench/verify/run.py --render bench/verify/results.json

A repo entry with `path` instead of `url` runs on a local repository (no
network), which is how the offline tests and the self-run work. Clones are
shallow, live under --work (default $TMPDIR/yonk-verify-bench) and are
deleted after each repo unless --keep. Only cloning and the repos' `setup`
commands (pip install, go mod download) touch the network.
"""

from __future__ import annotations

import argparse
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
import xml.etree.ElementTree as ET
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent

CODE_EXTS = {".py", ".go", ".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"}
DEFAULT_TIMEOUT = 900


# ---------------------------------------------------------------------------
# Pure helpers (unit-tested offline).


def is_test_path(path: str) -> bool:
    """Whether `path` is test code, by the conventions `yonk verify` uses to
    find test files, plus test helpers (`conftest.py`, `testdata/`, files
    under a `tests/` or `test/` directory)."""
    parts = path.split("/")
    name = parts[-1]
    if any(p in ("tests", "test", "__tests__", "testdata", "testing") for p in parts[:-1]):
        return True
    if name == "conftest.py" or name.endswith("_test.go"):
        return True
    if name.endswith(".py") and (name.startswith("test_") or name.endswith("_test.py")):
        return True
    # `x.test.ts`, and Vitest's typecheck and property-test variants
    # (`x.test-d.ts`, `x.test-prop.ts`), which a Vitest project can run.
    return bool(re.search(r"\.(test|spec)(-[a-z]+)?\.[cm]?[jt]sx?$", name))


def is_source_code(path: str) -> bool:
    """A non-test file in a language `yonk verify` maps."""
    return Path(path).suffix in CODE_EXTS and not is_test_path(path)


def classify(paths: list[str]) -> dict:
    src = [p for p in paths if is_source_code(p)]
    tests = [p for p in paths if is_test_path(p)]
    return {"src": src, "tests": tests, "other": [p for p in paths if p not in src and p not in tests]}


def pytest_failures(junit_xml: str) -> set[str]:
    """Test files with a failing or erroring test case in a pytest junit
    report (`-o junit_family=xunit1` gives each case a `file`)."""
    try:
        root = ET.fromstring(junit_xml)
    except ET.ParseError:
        return set()
    failed = set()
    for case in root.iter("testcase"):
        if case.find("failure") is None and case.find("error") is None:
            continue
        f = case.get("file")
        if not f:
            cls = case.get("classname") or case.get("name") or ""
            # `tests.test_x.TestY` -> tests/test_x.py (the first module-like prefix).
            mods = cls.split(".")
            for i in range(len(mods), 0, -1):
                if mods[i - 1].startswith("test") or mods[i - 1].endswith("_test"):
                    f = "/".join(mods[:i]) + ".py"
                    break
        if f:
            failed.add(f)
    return failed


def go_failures(output: str) -> set[str]:
    """Import paths of the packages `go test` reports as failing."""
    failed = set()
    for line in output.splitlines():
        m = re.match(r"^FAIL\s+(\S+)", line)
        if m and m.group(1) not in ("", "FAIL"):
            failed.add(m.group(1))
    return failed


def js_failures(report_json: str, clone: Path) -> set[str]:
    """Repo-relative test files that failed in a Jest `--json` or Vitest
    `json` reporter report (both name each file by absolute path). A file
    outside the clone, or an unreadable report, gives nothing."""
    try:
        results = json.loads(report_json).get("testResults", [])
    except (json.JSONDecodeError, AttributeError):
        return set()
    root = os.path.realpath(clone)
    failed = set()
    for r in results if isinstance(results, list) else []:
        if not isinstance(r, dict) or r.get("status") != "failed" or not r.get("name"):
            continue
        rel = os.path.relpath(os.path.realpath(os.path.join(root, r["name"])), root)
        if not rel.startswith(".."):
            failed.add(rel.replace(os.sep, "/"))
    return failed


def report_args(framework: str, report: Path) -> str:
    """Flags appended to `full_cmd` so the full run writes a report of its
    failing test files (empty for a framework without one)."""
    q = shlex.quote(str(report))
    return {
        "pytest": f" --junitxml={q} -o junit_family=xunit1",
        "vitest": f" --reporter=default --reporter=json --outputFile.json={q}",
        "jest": f" --json --outputFile={q}",
    }.get(framework, "")


def uncovered(failed_units: set[str], selection: dict, framework: str) -> list[str]:
    """Failing test units (pytest files, go package dirs) that verify's
    selection does not include. A full-mode selection covers everything."""
    if selection.get("mode") == "full":
        return []
    paths = [t.get("path", "") for t in selection.get("tests", [])]
    if framework == "go":
        have = {os.path.dirname(p) for p in paths}
    else:
        have = set(paths)
    return sorted(u for u in failed_units if u not in have)


def settle(first: dict, first_units: set[str], rerun) -> tuple[dict, set[str], dict | None]:
    """The verdict on a full-suite run, re-running a failure once.

    `first` is a `timed` result and `first_units` its failing units; `rerun()`
    runs the suite again and returns the same pair. A pass needs no rerun. A
    failure that passes on the rerun is a flake: the result is the passing
    rerun (one suite's time, like any other case, and not a timeout's), and
    the third value records the first failure. A failure that repeats stays a failure
    with the units that failed both times (all of either run's if none did).
    """
    if first["passed"]:
        return first, first_units, None
    second, second_units = rerun()
    if second["passed"]:
        flaky = {
            "exit": first["exit"],
            "seconds": first["seconds"],
            "rerun_seconds": second["seconds"],
            "failing_units": sorted(first_units),
            "tail": first["output"][-1500:],
        }
        return second, set(), flaky
    units = (first_units & second_units) or (first_units | second_units)
    return {**first, "exit": second["exit"], "output": second["output"]}, units, None


def speedup(full_seconds: float, verify_seconds: float) -> float | None:
    """Pooled speedup: total full-suite seconds over total verify seconds.

    This is the G3 number (see the module docstring, bead yonk-e9tv): every
    case counts, sub-second suites included, weighted by its seconds.
    """
    if full_seconds <= 0 or verify_seconds <= 0:
        return None
    return round(full_seconds / verify_seconds, 2)


def summarize(cases: list[dict]) -> dict:
    """Totals over the cases that ran (not skipped)."""
    ran = [c for c in cases if not c.get("skipped")]
    broken = [c for c in ran if not c["full"]["passed"]]
    caught = [c for c in broken if not c["verify"]["passed"]]
    t_full = sum(c["full"]["seconds"] for c in ran)
    t_verify = sum(c["verify"]["seconds"] for c in ran)
    modes: dict[str, int] = {}
    for c in ran:
        m = c["selection"].get("mode", "error")
        modes[m] = modes.get(m, 0) + 1
    fractions = [
        c["selection"]["selected"] / c["selection"]["total_tests"]
        for c in ran
        if c["selection"].get("total_tests")
    ]
    return {
        "cases": len(ran),
        "skipped": len(cases) - len(ran),
        "broken": len(broken),
        "caught": len(caught),
        "missed": len(broken) - len(caught),
        "flaky": sum(1 for c in ran if c.get("flaky")),
        "verify_flaky": sum(1 for c in ran if c.get("verify_flaky")),
        "missed_units": sum(len(c.get("missed_units", [])) for c in broken),
        "verify_only_failures": sum(1 for c in ran if c["full"]["passed"] and not c["verify"]["passed"]),
        "full_seconds": round(t_full, 2),
        "verify_seconds": round(t_verify, 2),
        "saved_pct": round(100 * (1 - t_verify / t_full), 1) if t_full > 0 else None,
        "speedup": speedup(t_full, t_verify),
        "median_full_seconds": round(statistics.median([c["full"]["seconds"] for c in ran]), 2) if ran else None,
        "median_verify_seconds": round(statistics.median([c["verify"]["seconds"] for c in ran]), 2) if ran else None,
        "median_selection_seconds": round(statistics.median([c["selection_seconds"] for c in ran]), 2) if ran else None,
        "modes": dict(sorted(modes.items())),
        "mean_selected_fraction": round(sum(fractions) / len(fractions), 3) if fractions else None,
    }


def markdown(result: dict) -> str:
    rows = [
        "| Repo (HEAD) | Cases | Broken | Caught by verify | Missed | Flaky | Full suite (s) | `yonk verify` (s) | Time saved | Speedup | Modes (selected/full/none) | Mean tests selected |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|",
    ]

    def row(label: str, s: dict) -> str:
        modes = s["modes"]
        frac = "" if s["mean_selected_fraction"] is None else f"{100 * s['mean_selected_fraction']:.0f}%"
        saved = "" if s["saved_pct"] is None else f"{round(s['saved_pct'])}%"
        # From the seconds, not the `speedup` key, so older results render too.
        ratio = speedup(s["full_seconds"], s["verify_seconds"])
        fast = "" if ratio is None else f"{ratio:.1f}x"
        return (
            f"| {label} | {s['cases']} | {s['broken']} | {s['caught']} | {s['missed']} | {s.get('flaky', 0) + s.get('verify_flaky', 0)} | "
            f"{s['full_seconds']:.1f} | {s['verify_seconds']:.1f} | {saved} | {fast} | "
            f"{modes.get('selected', 0)}/{modes.get('full', 0)}/{modes.get('none', 0)} | {frac} |"
        )

    for r in result["repos"]:
        if r.get("error"):
            rows.append(f"| {r['name']} | error: {r['error']} | | | | | | | | | | |")
            continue
        rows.append(row(f"{r['name']} (`{r['head'][:10]}`)", r["summary"]))
    rows.append(row("**Total**", result["totals"]))
    return "\n".join(rows) + "\n"


# ---------------------------------------------------------------------------
# Running.


def sh(args, cwd, env=None, timeout=None, check=True) -> subprocess.CompletedProcess:
    p = subprocess.run(args, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)
    if check and p.returncode != 0:
        raise RuntimeError(f"{' '.join(map(str, args))}: {p.stderr.strip()[-500:]}")
    return p


def git(repo: Path, *args, check=True) -> str:
    return sh(["git", *args], cwd=repo, check=check).stdout


def timed(cmd: str, cwd: Path, env: dict, timeout: int) -> dict:
    start = time.monotonic()
    try:
        p = subprocess.run(cmd, shell=True, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)
        code, out = p.returncode, p.stdout + p.stderr
    except subprocess.TimeoutExpired as e:
        raw = e.stdout or ""
        code, out = None, raw.decode(errors="replace") if isinstance(raw, bytes) else raw
    return {"passed": code == 0, "exit": code, "seconds": round(time.monotonic() - start, 3), "output": out}


class Repo:
    def __init__(self, cfg: dict, work: Path, yonk: str):
        self.cfg = cfg
        self.name = cfg["name"]
        self.framework = cfg.get("framework", "pytest")
        self.dir = work / self.name
        self.clone = self.dir / "src"
        self.yonk = yonk
        self.timeout = int(cfg.get("timeout", DEFAULT_TIMEOUT))
        self.deselect = list(cfg.get("deselect", []))
        if self.deselect and self.framework != "pytest":
            raise ValueError(f"{self.name}: `deselect` needs framework = \"pytest\"")

    def subst(self, s: str) -> str:
        return s.replace("{clone}", str(self.clone)).replace("{dir}", str(self.dir))

    def env(self) -> dict:
        env = dict(os.environ)
        venv = self.dir / "venv" / "bin"
        if venv.is_dir():
            env["PATH"] = f"{venv}{os.pathsep}{env['PATH']}"
            env["VIRTUAL_ENV"] = str(venv.parent)
        for k, v in self.cfg.get("env", {}).items():
            env[k] = self.subst(v)
        # Same rules for both sides: no result caches, no pytest cache files.
        env.setdefault("GOFLAGS", "-count=1")
        # `deselect` goes through PYTEST_ADDOPTS so the full suite and
        # `yonk verify` drop the same tests (pytest splits it with shlex).
        skip = "".join(f" --deselect {shlex.quote(d)}" for d in self.deselect)
        env["PYTEST_ADDOPTS"] = (env.get("PYTEST_ADDOPTS", "") + skip + " -p no:cacheprovider").strip()
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        return env

    def prepare(self, depth: int) -> str:
        if self.dir.exists():
            shutil.rmtree(self.dir)
        self.dir.mkdir(parents=True)
        ref = self.cfg.get("head") or self.cfg.get("branch") or "HEAD"
        if "path" in self.cfg:
            src = Path(self.subst(self.cfg["path"])).resolve()
            sh(["git", "clone", "-q", "--no-hardlinks", str(src), str(self.clone)], cwd=self.dir)
        else:
            args = ["git", "clone", "-q", "--depth", str(depth), "--no-tags"]
            if self.cfg.get("branch"):
                args += ["--branch", self.cfg["branch"]]
            sh(args + [self.cfg["url"], str(self.clone)], cwd=self.dir, timeout=600)
            if self.cfg.get("head") and git(self.clone, "cat-file", "-t", self.cfg["head"], check=False).strip() != "commit":
                sh(["git", "fetch", "-q", "--depth", str(depth), "origin", self.cfg["head"]], cwd=self.clone, timeout=600)
        git(self.clone, "checkout", "-q", "--detach", ref)
        head = git(self.clone, "rev-parse", "HEAD").strip()
        # Runner and packaging output is not part of any diff.
        with open(self.clone / ".git" / "info" / "exclude", "a") as f:
            f.write("\n__pycache__/\n*.egg-info/\n.pytest_cache/\nnode_modules/\n")
        if self.cfg.get("venv"):
            sh([sys.executable, "-m", "venv", "--system-site-packages", str(self.dir / "venv")], cwd=self.dir)
        for cmd in self.cfg.get("setup", []):
            p = subprocess.run(self.subst(cmd), shell=True, cwd=self.clone, env=self.env(), capture_output=True, text=True, timeout=1800)
            if p.returncode != 0:
                raise RuntimeError(f"setup `{cmd}`: {(p.stdout + p.stderr).strip()[-500:]}")
        return head

    def build(self, env: dict) -> str | None:
        """Run the config's `build` commands in the clone, so build output
        the tests read (remeda's `dist/`, which `test/size.test.ts` checks
        against an inline snapshot) matches the tree under test instead of
        the head that `setup` built. Untimed: neither side of a case pays
        for it. Returns None, or the failing command and its output tail."""
        for cmd in self.cfg.get("build", []):
            try:
                p = subprocess.run(self.subst(cmd), shell=True, cwd=self.clone, env=env, capture_output=True, text=True, timeout=self.timeout)
            except subprocess.TimeoutExpired:
                return f"`{cmd}`: timed out after {self.timeout} s"
            if p.returncode != 0:
                return f"`{cmd}`: {(p.stdout + p.stderr).strip()[-800:]}"
        return None

    def candidates(self, head: str, scan: int, want: int) -> list[dict]:
        out = git(self.clone, "rev-list", "--first-parent", "--no-merges", f"--max-count={scan}", head)
        found = []
        for c in out.split():
            if git(self.clone, "cat-file", "-t", f"{c}^", check=False).strip() != "commit":
                continue  # the shallow boundary
            paths = git(self.clone, "diff", "--name-only", "--no-renames", f"{c}^", c).split("\n")
            cls = classify([p for p in paths if p])
            if not cls["src"]:
                continue
            found.append({"commit": c, **cls})
            if len(found) >= want:
                break
        return found

    def reset(self, commit: str):
        git(self.clone, "reset", "-q", "--hard")
        git(self.clone, "clean", "-q", "-fd")
        git(self.clone, "checkout", "-q", "--detach", commit)

    def apply(self, old: str, new: str, paths: list[str] | None):
        """Apply `git diff old new [-- paths]` to the index and worktree."""
        diff = sh(["git", "diff", "--binary", "--no-renames", old, new, "--", *(paths or [])], cwd=self.clone).stdout
        if diff:
            p = subprocess.run(["git", "apply", "--index", "--whitespace=nowarn"], cwd=self.clone, input=diff, capture_output=True, text=True)
            if p.returncode != 0:
                raise RuntimeError(f"git apply: {p.stderr.strip()[-300:]}")

    def full(self, env: dict, junit: Path) -> tuple[dict, set[str]]:
        cmd = self.cfg["full_cmd"] + report_args(self.framework, junit)
        if junit.exists():
            junit.unlink()
        r = timed(cmd, self.clone, env, self.timeout)
        units: set[str] = set()
        if not r["passed"]:
            if self.framework == "pytest" and junit.is_file():
                units = pytest_failures(junit.read_text(errors="replace"))
            elif self.framework in ("vitest", "jest") and junit.is_file():
                units = js_failures(junit.read_text(errors="replace"), self.clone)
            elif self.framework == "go":
                units = self.go_dirs(go_failures(r["output"]), env)
        if junit.exists():
            junit.unlink()
        return r, units

    def full_retry(self, env: dict, junit: Path) -> tuple[dict, set[str], dict | None]:
        """`full`, re-run once on failure (see `settle`)."""
        first, units = self.full(env, junit)
        return settle(first, units, lambda: self.full(env, junit))

    def go_dirs(self, import_paths: set[str], env: dict) -> set[str]:
        """Repo-relative directories of Go packages, by import path."""
        if not import_paths:
            return set()
        p = subprocess.run(["go", "list", "-f", "{{.ImportPath}} {{.Dir}}", "./..."], cwd=self.clone, env=env, capture_output=True, text=True)
        dirs = {}
        for line in p.stdout.splitlines():
            ip, _, d = line.partition(" ")
            rel = os.path.relpath(d, self.clone)
            dirs[ip] = "" if rel == "." else rel
        return {dirs.get(ip, ip) for ip in import_paths}

    def case(self, cand: dict, kind: str) -> dict:
        c = cand["commit"]
        parent = git(self.clone, "rev-parse", f"{c}^").strip()
        base = c if kind == "revert" else parent
        env = self.env()
        junit = self.dir / ("report.json" if self.framework in ("vitest", "jest") else "junit.xml")
        rec = {"commit": c, "kind": kind, "base": base, "src_files": cand["src"], "test_files": cand["tests"]}
        self.reset(base)
        build_error = self.build(env)
        if build_error:
            rec["skipped"] = "build fails at the base"
            rec["base_tail"] = build_error
            return rec
        base_run, _, base_flaky = self.full_retry(env, junit)
        rec["base_full"] = {k: base_run[k] for k in ("passed", "exit", "seconds")}
        if base_flaky:
            rec["base_flaky"] = base_flaky
        if not base_run["passed"]:
            rec["skipped"] = "full suite fails at the base"
            rec["base_tail"] = base_run["output"][-800:]
            return rec
        if kind == "revert":
            self.apply(c, parent, cand["src"])
        else:
            self.apply(parent, c, None)
        # Rebuild for the working tree too; a build that fails here would
        # leave the base's output behind for both runs, so the case is
        # skipped rather than measured against stale artifacts.
        build_error = self.build(env)
        if build_error:
            rec["skipped"] = "build fails on the working tree"
            rec["build_tail"] = build_error
            return rec
        full, units, flaky = self.full_retry(env, junit)
        if flaky:
            rec["flaky"] = flaky
        verify_cmd = f"{shlex.quote(self.yonk)} verify --base {base}"
        verify, _, verify_flaky = settle(
            timed(verify_cmd, self.clone, env, self.timeout),
            set(),
            lambda: (timed(verify_cmd, self.clone, env, self.timeout), set()),
        )
        if verify_flaky:
            rec["verify_flaky"] = verify_flaky
        start = time.monotonic()
        sel = subprocess.run([self.yonk, "verify", "--base", base, "--json"], cwd=self.clone, env=env, capture_output=True, text=True)
        rec["selection_seconds"] = round(time.monotonic() - start, 3)
        try:
            selection = json.loads(sel.stdout)
        except json.JSONDecodeError:
            selection = {"mode": "error", "error": sel.stderr.strip()[-300:]}
        rec["full"] = {k: full[k] for k in ("passed", "exit", "seconds")}
        rec["verify"] = {k: verify[k] for k in ("passed", "exit", "seconds")}
        rec["selection"] = {
            "mode": selection.get("mode"),
            "reason": selection.get("reason"),
            "selected": selection.get("selected", 0),
            "total_tests": selection.get("total_tests", 0),
            "tests": [t.get("path") for t in selection.get("tests", [])][:50],
        }
        rec["failing_units"] = sorted(units)
        rec["missed_units"] = uncovered(units, selection, self.framework)
        if full["passed"] != verify["passed"]:
            # A disagreement is the interesting part: keep both tails.
            rec["full_tail"] = full["output"][-1500:]
            rec["verify_tail"] = verify["output"][-1500:]
        return rec


def run_repo(cfg: dict, args, yonk: str) -> dict:
    try:
        repo = Repo(cfg, args.work, yonk)
    except ValueError as e:
        return {"name": cfg.get("name", "?"), "url": cfg.get("url") or cfg.get("path"), "error": f"config: {e}"}
    out = {"name": repo.name, "url": cfg.get("url") or cfg.get("path"), "framework": repo.framework}
    if repo.deselect:
        out["deselect"] = repo.deselect
    try:
        want = args.cases or int(cfg.get("cases", 20))
        scan = int(cfg.get("scan", 200))
        head = repo.prepare(depth=scan + 2)
        out["head"] = head
        cands = repo.candidates(head, scan, want)
        cases = []
        for i, cand in enumerate(cands, 1):
            try:
                rec = repo.case(cand, args.kind)
            except (RuntimeError, OSError, subprocess.SubprocessError) as e:
                rec = {"commit": cand["commit"], "skipped": f"error: {e}"}
            cases.append(rec)
            status = rec.get("skipped") or (
                f"full {'pass' if rec['full']['passed'] else 'FAIL'} {rec['full']['seconds']:.1f}s, "
                f"verify {'pass' if rec['verify']['passed'] else 'FAIL'} {rec['verify']['seconds']:.1f}s "
                f"({rec['selection']['mode']} {rec['selection']['selected']}/{rec['selection']['total_tests']})"
            )
            print(f"  [{repo.name} {i}/{len(cands)}] {cand['commit'][:10]}: {status}", file=sys.stderr, flush=True)
        out["cases"] = cases
        out["summary"] = summarize(cases)
    except (RuntimeError, OSError, subprocess.SubprocessError, KeyError) as e:
        out["error"] = str(e)[:500]
    finally:
        if not args.keep and repo.dir.exists():
            shutil.rmtree(repo.dir, ignore_errors=True)
    return out


def yonk_version(yonk: str) -> str:
    try:
        return subprocess.run([yonk, "--version"], capture_output=True, text=True).stdout.strip()
    except OSError:
        return "unknown"


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--config", type=Path, default=HERE / "repos.toml")
    ap.add_argument("--only", default="")
    ap.add_argument("--cases", type=int, default=0, help="cases per repo (default: the config's)")
    ap.add_argument("--kind", choices=["revert", "commit"], default="revert")
    ap.add_argument("--work", type=Path, default=Path(tempfile.gettempdir()) / "yonk-verify-bench")
    ap.add_argument("--yonk", default=os.environ.get("YONK_BIN", ""))
    ap.add_argument("--out", type=Path, default=None)
    ap.add_argument("--markdown", type=Path, default=None)
    ap.add_argument("--keep", action="store_true", help="keep clones under --work")
    ap.add_argument("--render", type=Path, default=None, help="print the table of a results JSON and exit")
    args = ap.parse_args(argv)
    if args.render:
        sys.stdout.write(markdown(json.loads(args.render.read_text())))
        return 0

    yonk = args.yonk
    if not yonk:
        sh(["cargo", "build", "--release", "-p", "yonk"], cwd=ROOT)
        yonk = str(ROOT / "target" / "release" / "yonk")
    yonk = str(Path(yonk).resolve())
    cfg = tomllib.loads(args.config.read_text())
    only = {n for n in args.only.split(",") if n}
    repos = [r for r in cfg.get("repo", []) if not only or r["name"] in only]
    args.work.mkdir(parents=True, exist_ok=True)

    results = []
    for r in repos:
        print(f"== {r['name']}", file=sys.stderr, flush=True)
        results.append(run_repo(r, args, yonk))
    all_cases = [c for r in results for c in r.get("cases", [])]
    result = {
        "run": time.strftime("%Y%m%dT%H%M%SZ", time.gmtime()),
        "yonk": yonk_version(yonk),
        "kind": args.kind,
        "repos": results,
        "totals": summarize(all_cases),
    }
    text = json.dumps(result, indent=2) + "\n"
    if args.out:
        args.out.write_text(text)
    else:
        sys.stdout.write(text)
    md = markdown(result)
    if args.markdown:
        args.markdown.write_text(md)
    print(md, file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
