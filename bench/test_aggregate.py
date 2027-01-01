"""Tests for the multi-tool benchmark (bench/run.sh --tools, bench/tools.sh and
the per-tool columns of bench/aggregate.py; bead yonk-slg.7.2), and the
agent-PR corpus as a config (bead yonk-m0fk).

All offline. The aggregation tests use fake `yonk bench --json` documents.
The run.sh tests build a small local repository with one conflicted merge
and run the whole script on it, with the yonk binary from `$YONK_BIN` or the
newest build under `target/`; without one they are skipped.

    python3 -m unittest discover -s bench -p test_aggregate.py
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(HERE))
import aggregate  # noqa: E402

CONFIG = """
[[repo]]
name = "acme/one"
url = "https://example.invalid/acme/one"
commit = "{c}"
language = "python"
max_merges = 10

[[repo]]
name = "acme/two"
url = "https://example.invalid/acme/two"
commit = "{c}"
language = "go"
max_merges = 10
""".format(c="a" * 40)


def bench_doc(merges, git, removed, added, differs, flagged, driver_errors=None, tool=None):
    """A fake `yonk bench --json` document with these summary counts."""
    s = {
        "merges": merges,
        "skipped": 0,
        "git_conflicted_merges": 1,
        "yonk_conflicted_merges": 1,
        "git_conflicts": git,
        "yonk_conflicts": git - removed + added,
        "conflicts_removed": removed,
        "conflicts_added": added,
        "matches_human": 0,
        "differs_from_human": 1,
        "removed_flagged": flagged,
    }
    doc = {
        "summary": s,
        "merges": [],
        "human": {
            "files_compared": removed,
            "matches_human": removed - differs,
            "matches_human_ws": 0,
            "differs_from_human": differs,
        },
    }
    if driver_errors is not None:
        s["driver_errors"] = driver_errors
        doc["tool"] = tool
        doc["driver_errors"] = []
    return doc


def write(path, obj):
    path.write_text(json.dumps(obj), encoding="utf-8")


def meta(seconds=2.0, status="ok", error=None):
    return {"status": status, "error": error, "seconds": seconds, "yonk_version": "yonk 0.1.0", "jobs": None}


class Workdir:
    """A work directory with a config and per-repo, per-tool fake runs."""

    def __init__(self, d):
        self.d = Path(d)
        self.config = self.d / "repos.toml"
        self.config.write_text(CONFIG, encoding="utf-8")

    def run(self, slug, tool, doc, m=None):
        sfx = "" if tool == "yonk" else "@" + tool
        write(self.d / f"{slug}{sfx}.meta.json", m or meta())
        if doc is not None:
            write(self.d / f"{slug}{sfx}.bench.json", doc)

    def tools(self, entries):
        write(self.d / "tools.json", entries)

    def combine(self, *extra):
        out, md = self.d / "results.json", self.d / "results.md"
        rc = aggregate.main(["combine", str(self.config), str(self.d), str(out), str(md), *extra])
        assert rc == 0
        return json.loads(out.read_text()), md.read_text()


def quiet(fn):
    """Run fn with stdout discarded (combine prints the markdown)."""
    import contextlib
    import io

    with contextlib.redirect_stdout(io.StringIO()):
        return fn()


class PerToolAggregation(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="yonk-agg-test-")
        self.w = Workdir(self.tmp.name)
        # Two tools, two repos: yonk (built-in) and mergiraf (a driver).
        self.w.run("acme-one", "yonk", bench_doc(10, 6, 5, 1, 1, 1))
        self.w.run("acme-two", "yonk", bench_doc(8, 4, 3, 0, 0, 0))
        self.w.run("acme-one", "mergiraf", bench_doc(10, 6, 2, 2, 1, 0, driver_errors=1, tool="mergiraf"))
        self.w.run("acme-two", "mergiraf", bench_doc(8, 4, 1, 0, 1, 1, driver_errors=0, tool="mergiraf"))
        self.w.tools(
            [
                {"name": "git", "status": "ok", "driver": None, "version": "git version 2.43.0", "note": None},
                {"name": "yonk", "status": "ok", "driver": None, "version": "yonk 0.1.0", "note": None},
                {"name": "mergiraf", "status": "ok", "driver": "mergiraf merge --git %O %A %B -p %P -l %L",
                 "version": "mergiraf 0.20.0", "note": None},
                {"name": "weave", "status": "skipped", "driver": None, "version": None,
                 "note": "weave-driver is not installed (not on PATH)"},
            ]
        )

    def tearDown(self):
        self.tmp.cleanup()

    def test_two_runs_make_the_per_tool_table(self):
        doc, md = quiet(lambda: self.w.combine("--tools", "git,yonk,mergiraf,weave"))
        t = doc["tools"]
        self.assertEqual([x["name"] for x in t["tools"]], ["git", "yonk", "mergiraf", "weave"])
        one = t["repos"][0]["runs"]
        self.assertEqual(
            one["mergiraf"]["counts"],
            {"merges": 10, "git_conflicts": 6, "conflicts_removed": 2, "conflicts_added": 2,
             "differs_from_human": 1, "false_clean_merges": 0, "driver_errors": 1},
        )
        self.assertEqual(one["yonk"]["counts"]["false_clean_merges"], 1)
        self.assertEqual(one["yonk"]["counts"]["driver_errors"], 0)
        self.assertEqual(one["weave"]["status"], "skipped")
        self.assertNotIn("git", one)  # the baseline is a column, not a row
        tot = t["totals"]
        self.assertEqual(
            {k: tot["yonk"][k] for k in aggregate.TOOL_KEYS},
            {"merges": 18, "git_conflicts": 10, "conflicts_removed": 8, "conflicts_added": 1,
             "differs_from_human": 1, "false_clean_merges": 1, "driver_errors": 0},
        )
        self.assertEqual(
            {k: tot["mergiraf"][k] for k in aggregate.TOOL_KEYS},
            {"merges": 18, "git_conflicts": 10, "conflicts_removed": 3, "conflicts_added": 2,
             "differs_from_human": 2, "false_clean_merges": 1, "driver_errors": 1},
        )
        self.assertEqual(tot["mergiraf"]["repos_run"], 2)
        self.assertNotIn("weave", tot)
        # The markdown: the Yonk table first, then the per-tool rows.
        self.assertIn("| Repo | Tool | Merges | Git conflicts | Removed | Added over git", md)
        self.assertIn("| [acme/one](https://example.invalid/acme/one) | mergiraf | 10 | 6 | 2 | 2 | 1 | 0 | 1 | 2 |", md)
        self.assertIn("| **Total (2 of 2 repos)** | **yonk** | 18 | 10 | 8 | 1 | 1 | 1 | 0 | 4 |", md)
        self.assertIn("| **Total (2 of 2 repos)** | **mergiraf** | 18 | 10 | 3 | 2 | 2 | 1 | 1 | 4 |", md)
        self.assertIn("weave: skipped (weave-driver is not installed (not on PATH)).", md)
        self.assertIn("Versions: yonk 0.1.0, mergiraf 0.20.0.", md)
        self.assertLess(md.index("Yonk would have removed"), md.index("Per tool"))

    def test_every_tool_records_removals_per_kind(self):
        def doc(code, config, tool=None):
            d = bench_doc(10, 6, code + config, 0, 0, 0, tool=tool)
            d["summary"]["by_kind"] = {
                "code": {"git_conflicts": 4, "removed": code, "added": 1},
                "config": {"git_conflicts": 2, "removed": config, "added": 0},
            }
            return d

        self.w.run("acme-one", "yonk", doc(3, 2))
        self.w.run("acme-two", "yonk", doc(1, 1))
        self.w.run("acme-one", "mergiraf", doc(2, 0, "mergiraf"))
        self.w.run("acme-two", "mergiraf", doc(4, 1, "mergiraf"))
        out, _ = quiet(lambda: self.w.combine("--tools", "yonk,mergiraf"))
        t = out["tools"]
        self.assertEqual(
            t["repos"][0]["runs"]["mergiraf"]["counts"]["by_kind"]["code"],
            {"git_conflicts": 4, "removed": 2, "added": 1},
        )
        for tool, code, config in (("yonk", 4, 3), ("mergiraf", 6, 1)):
            by_kind = t["totals"][tool]["by_kind"]
            self.assertEqual(by_kind["code"], {"git_conflicts": 8, "removed": code, "added": 2})
            self.assertEqual(by_kind["config"], {"git_conflicts": 4, "removed": config, "added": 0})

    def test_a_tool_with_a_run_without_by_kind_has_no_partial_sum(self):
        d = bench_doc(10, 6, 2, 0, 0, 0, tool="mergiraf")
        d["summary"]["by_kind"] = {"code": {"git_conflicts": 6, "removed": 2, "added": 0}}
        self.w.run("acme-one", "mergiraf", d)
        out, _ = quiet(lambda: self.w.combine("--tools", "yonk,mergiraf"))
        t = out["tools"]
        self.assertIn("by_kind", t["repos"][0]["runs"]["mergiraf"]["counts"])
        self.assertNotIn("by_kind", t["repos"][1]["runs"]["mergiraf"]["counts"])
        self.assertNotIn("by_kind", t["totals"]["mergiraf"])
        self.assertNotIn("by_kind", t["totals"]["yonk"])

    def test_a_malformed_by_kind_is_an_error_row(self):
        for i, bad in enumerate(([1], {"code": 3}, {"code": {"removed": "x"}})):
            with self.subTest(i=i):
                d = bench_doc(10, 6, 2, 0, 0, 0, tool="mergiraf")
                d["summary"]["by_kind"] = bad
                self.w.run("acme-one", "mergiraf", d)
                out, _ = quiet(lambda: self.w.combine("--tools", "yonk,mergiraf"))
                run = out["tools"]["repos"][0]["runs"]["mergiraf"]
                self.assertEqual(run["status"], "error")
                self.assertIn("invalid yonk bench JSON", run["error"])

    def test_single_tool_output_is_unchanged(self):
        before, md_before = quiet(lambda: self.w.combine())
        after, md_after = quiet(lambda: self.w.combine("--tools", "yonk"))
        for d in (before, after):
            d.pop("generated_at")
            self.assertNotIn("tools", d)
        self.assertEqual(before, after)
        self.assertEqual(md_before, md_after)
        self.assertNotIn("Per tool", md_after)

    def test_a_failed_or_missing_tool_run_is_an_error_row_not_zeros(self):
        (self.w.d / "acme-two@mergiraf.bench.json").unlink()
        self.w.run("acme-two", "mergiraf", None, meta(status="error", error="yonk bench failed: boom"))
        doc, md = quiet(lambda: self.w.combine("--tools", "yonk,mergiraf"))
        run = doc["tools"]["repos"][1]["runs"]["mergiraf"]
        self.assertEqual(run["status"], "error")
        self.assertIsNone(run["counts"])
        self.assertEqual(doc["tools"]["totals"]["mergiraf"]["repos_run"], 1)
        self.assertIn("| mergiraf | error: yonk bench failed: boom |", md)
        self.assertIn("| **Total (1 of 2 repos)** | **mergiraf** |", md)

    def test_no_tools_json_assumes_every_tool_ran(self):
        (self.w.d / "tools.json").unlink()
        doc, _ = quiet(lambda: self.w.combine("--tools", "yonk,mergiraf"))
        self.assertEqual([t["status"] for t in doc["tools"]["tools"]], ["ok", "ok"])
        self.assertEqual(doc["tools"]["totals"]["mergiraf"]["conflicts_removed"], 3)

    def test_malformed_runs_are_error_rows_not_crashes(self):
        (self.w.d / "acme-one@mergiraf.meta.json").write_text("{not json")
        (self.w.d / "acme-two@mergiraf.bench.json").write_text('{"summary": {"merges": "x|y"}}')
        doc, md = quiet(lambda: self.w.combine("--tools", "yonk,mergiraf"))
        runs = [r["runs"]["mergiraf"] for r in doc["tools"]["repos"]]
        self.assertEqual([r["status"] for r in runs], ["error", "error"])
        self.assertIn("invalid meta JSON", runs[0]["error"])
        self.assertIn("invalid yonk bench JSON", runs[1]["error"])
        self.assertNotIn("x|y", md)
        self.assertEqual(doc["tools"]["totals"]["mergiraf"]["repos_run"], 0)

    def test_parse_tools(self):
        self.assertEqual(aggregate.parse_tools(None), ["yonk"])
        self.assertEqual(aggregate.parse_tools("git, yonk,,yonk,weave"), ["git", "yonk", "weave"])

    def test_differs_falls_back_to_the_summary_without_human(self):
        d = bench_doc(5, 2, 2, 0, 0, 0)
        del d["human"]
        d["summary"]["differs_from_human"] = 3
        self.assertEqual(aggregate.tool_counts(d)["differs_from_human"], 3)


def tools_sh(*args, env=None):
    return subprocess.run(
        ["bash", str(HERE / "tools.sh"), *args], capture_output=True, text=True, env=env
    )


def env_without_tools():
    """PATH with only the basics, so weave-driver and mergiraf are absent."""
    env = dict(os.environ)
    dirs = [os.path.dirname(shutil.which(b)) for b in ("bash", "git", "python3", "sed", "date", "cut")]
    env["PATH"] = os.pathsep.join(dict.fromkeys(d for d in dirs if d))
    return env


class ToolsSh(unittest.TestCase):
    def test_driver_lines(self):
        with tempfile.TemporaryDirectory() as d:
            fake = Path(d) / "mergiraf"
            fake.write_text("#!/bin/sh\necho mergiraf 9.9\n")
            fake.chmod(0o755)
            r = tools_sh("driver", "mergiraf", "--mergiraf", str(fake))
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout.strip(), f"'{fake}' merge --git %O %A %B -p %P -l %L --timeout 60000")
            r = tools_sh("driver", "weave", "--weave", str(fake))
            self.assertEqual(r.stdout.strip(), f"'{fake}' %O %A %B %L %P")
            r = tools_sh("version", "mergiraf", "--mergiraf", str(fake))
            self.assertEqual(r.stdout.strip(), "mergiraf 9.9")

    def test_missing_tool_is_a_note_with_exit_3(self):
        r = tools_sh("driver", "mergiraf", env=env_without_tools())
        self.assertEqual(r.returncode, 3)
        self.assertIn("skipped: mergiraf is not installed", r.stdout)
        r = tools_sh("driver", "weave", "--weave", "/nonexistent/weave-driver")
        self.assertEqual(r.returncode, 3)
        self.assertIn("not found at /nonexistent/weave-driver", r.stdout)

    def test_git_and_yonk_need_no_driver(self):
        for t in ("git", "yonk"):
            r = tools_sh("driver", t)
            self.assertEqual((r.returncode, r.stdout), (0, ""))

    def test_unknown_tool_is_an_error(self):
        self.assertEqual(tools_sh("driver", "diff3").returncode, 2)

    def test_weave_pin_is_the_benchmarked_version(self):
        # bead yonk-4rvc: the install pin names the weave the published run used.
        import re
        sh = (HERE / "tools.sh").read_text()
        pins = set(re.findall(r"weave v(\d+\.\d+\.\d+)", sh))
        pins |= set(re.findall(r"--tag v(\d+\.\d+\.\d+) weave-driver", sh))
        self.assertEqual(pins, {"0.7.1"})
        doc = (ROOT / "docs" / "BENCHMARK.md").read_text()
        self.assertIn("| weave 0.7.1 |", doc)



FAKE_MERGIRAF = "#!/bin/sh\necho mergiraf 0.20.0\n"


class InstallMergiraf(unittest.TestCase):
    """`tools.sh install mergiraf` (bead yonk-uvej): the codeberg.org release
    first, `cargo install --locked` from crates.io when that download fails.
    Offline: curl and cargo are fakes that log their arguments."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.fakes = self.d / "fakes"
        self.fakes.mkdir()
        self.root = self.d / "root"
        self.log = self.d / "calls.log"
        self.env = env_without_tools()
        for b in ("tar", "gzip", "find", "head", "grep", "mkdir", "mktemp", "cp", "rm", "chmod", "uname", "dirname"):
            w = shutil.which(b)
            if w:
                self.env["PATH"] += os.pathsep + os.path.dirname(w)
        self.env["PATH"] = str(self.fakes) + os.pathsep + self.env["PATH"]
        self.env["CALLS"] = str(self.log)

    def tearDown(self):
        self.tmp.cleanup()

    def fake(self, name, body):
        f = self.fakes / name
        f.write_text("#!/bin/sh\n" + f'echo "{name} $*" >> "$CALLS"\n' + body)
        f.chmod(0o755)

    def calls(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def install(self):
        return tools_sh("install", "mergiraf", "--root", str(self.root), env=self.env)

    def cargo_installs_binary(self):
        # Like cargo install --root R: the binary lands in R/bin.
        self.fake(
            "cargo",
            'while [ $# -gt 0 ]; do [ "$1" = --root ] && r="$2"; shift; done\n'
            f'mkdir -p "$r/bin" && printf \'{FAKE_MERGIRAF}\' > "$r/bin/mergiraf" && chmod +x "$r/bin/mergiraf"\n',
        )

    def test_codeberg_blocked_falls_back_to_cargo_install_pinned(self):
        self.fake("curl", "echo 'curl: (22) The requested URL returned error: 403' >&2\nexit 22\n")
        self.cargo_installs_binary()
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        dest = self.root.resolve() / "bin" / "mergiraf"
        self.assertEqual(r.stdout.strip(), str(dest))
        self.assertIn("falling back to crates.io", r.stderr)
        calls = self.calls()
        self.assertTrue(calls[0].startswith("curl ") and "codeberg.org" in calls[0], calls)
        self.assertIn(f"cargo install --locked mergiraf --version 0.20.0 --root {self.root.resolve()}", calls)
        # The installed binary is what bench/run.sh then gets via --mergiraf.
        v = tools_sh("version", "mergiraf", "--mergiraf", str(dest))
        self.assertEqual(v.stdout.strip(), "mergiraf 0.20.0")

    def test_prebuilt_download_skips_cargo(self):
        pkg = self.d / "pkg"
        pkg.mkdir()
        (pkg / "mergiraf").write_text(FAKE_MERGIRAF)
        (pkg / "mergiraf").chmod(0o755)
        tarball = self.d / "m.tar.gz"
        subprocess.run(["tar", "-czf", str(tarball), "-C", str(pkg), "mergiraf"], check=True)
        self.fake(
            "curl",
            'while [ $# -gt 0 ]; do [ "$1" = -o ] && o="$2"; shift; done\n' f'cp "{tarball}" "$o"\n',
        )
        self.cargo_installs_binary()
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), str(self.root.resolve() / "bin" / "mergiraf"))
        self.assertFalse(any(c.startswith("cargo") for c in self.calls()), self.calls())

    def test_wrong_version_download_is_not_accepted(self):
        pkg = self.d / "pkg"
        pkg.mkdir()
        (pkg / "mergiraf").write_text("#!/bin/sh\necho mergiraf 0.1.0\n")
        (pkg / "mergiraf").chmod(0o755)
        tarball = self.d / "m.tar.gz"
        subprocess.run(["tar", "-czf", str(tarball), "-C", str(pkg), "mergiraf"], check=True)
        self.fake("curl", 'while [ $# -gt 0 ]; do [ "$1" = -o ] && o="$2"; shift; done\n' f'cp "{tarball}" "$o"\n')
        self.cargo_installs_binary()
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(any(c.startswith("cargo install") for c in self.calls()), self.calls())

    def test_pinned_binary_already_there_is_reused(self):
        (self.root / "bin").mkdir(parents=True)
        (self.root / "bin" / "mergiraf").write_text(FAKE_MERGIRAF)
        (self.root / "bin" / "mergiraf").chmod(0o755)
        self.fake("curl", "exit 22\n")
        self.cargo_installs_binary()
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.calls(), [])

    def test_both_routes_failing_exits_1(self):
        self.fake("curl", "exit 22\n")
        self.fake("cargo", "exit 101\n")
        r = self.install()
        self.assertEqual(r.returncode, 1)
        self.assertIn("cargo install failed", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_no_cargo_exits_1_with_a_note(self):
        if shutil.which("cargo", path=self.env["PATH"]):
            self.skipTest("a real cargo is on the minimal PATH")
        self.fake("curl", "exit 22\n")
        r = self.install()
        self.assertEqual(r.returncode, 1)
        self.assertIn("cargo is not on PATH", r.stderr)

    def test_install_other_tools_is_a_usage_error(self):
        self.assertEqual(tools_sh("install", "weave", env=self.env).returncode, 2)

def find_yonk():
    cand = os.environ.get("YONK_BIN")
    if not cand:
        target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target")
        builds = [target / p / "yonk" for p in ("release", "debug")]
        builds = [b for b in builds if b.is_file()]
        if builds:
            cand = str(max(builds, key=lambda b: b.stat().st_mtime))
    return os.path.abspath(cand) if cand and os.path.isfile(cand) else None


YONK = find_yonk()


def git(cwd, *args, check=True):
    """git with its own identity: the machine may have none (CI containers)."""
    return subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "init.defaultBranch=main",
         "-c", "commit.gpgsign=false", *args],
        cwd=cwd, check=check, capture_output=True, text=True,
    )


def make_repo(path):
    """A repo whose one merge conflicts under git (both sides append a
    different function at the end of the file) and returns HEAD."""
    path.mkdir()
    git(path, "init", "-q")
    base = "def a():\n    return 1\n"
    ours = base + "\n\ndef b():\n    return 2\n"
    theirs = base + "\n\ndef c():\n    return 3\n"
    (path / "m.py").write_text(base)
    git(path, "add", ".")
    git(path, "commit", "-qm", "base")
    git(path, "checkout", "-qb", "side")
    (path / "m.py").write_text(theirs)
    git(path, "commit", "-qam", "theirs")
    git(path, "checkout", "-q", "main")
    (path / "m.py").write_text(ours)
    git(path, "commit", "-qam", "ours")
    r = git(path, "merge", "-q", "--no-ff", "side", check=False)
    # 1 is a conflict; 128 is a git that never merged.
    assert r.returncode == 1, f"the fixture merge must conflict under git: {r.returncode} {r.stderr}"
    (path / "m.py").write_text(ours + "\n\ndef c():\n    return 3\n")
    git(path, "add", ".")
    git(path, "commit", "-qm", "merge")
    head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=path, capture_output=True, text=True, check=True)
    return head.stdout.strip()


class MakeRepo(unittest.TestCase):
    def test_the_merge_is_a_merge_on_a_machine_without_a_git_identity(self):
        env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "EMAIL"))}
        # useConfigOnly: git must not guess an identity from the host name.
        env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_COUNT="1",
                   GIT_CONFIG_KEY_0="user.useConfigOnly", GIT_CONFIG_VALUE_0="true")
        with tempfile.TemporaryDirectory(prefix="yonk-makerepo-test-") as d, \
                mock.patch.dict(os.environ, env, clear=True):
            repo = Path(d) / "src"
            head = make_repo(repo)
            parents = git(repo, "rev-list", "--parents", "-n1", head).stdout.split()[1:]
        self.assertEqual(len(parents), 2)


CORPUS = """
[[merge]]
repo = "acme/one"
lang = "ts"
kind = "merge"
pr = 1
merge = "{a}"
parents = ["{b}", "{c}"]

[[merge]]
repo = "acme/two"
lang = "go"
kind = "squash"
pr = 2
merge = "{c}"
parents = ["{a}", "{b}"]

[[merge]]
repo = "acme/one"
lang = "ts"
kind = "squash"
pr = 3
merge = "{b}"
parents = ["{c}", "{a}"]
""".format(a="a" * 40, b="b" * 40, c="c" * 40)


class Corpus(unittest.TestCase):
    """The agent-PR corpus format as a run.sh config (bead yonk-m0fk)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="yonk-corpus-test-")
        self.path = Path(self.tmp.name) / "corpus.toml"

    def tearDown(self):
        self.tmp.cleanup()

    def load(self, text, **kw):
        self.path.write_text(text)
        return aggregate.load_repos(str(self.path), **kw)

    def test_repos_in_order_of_first_appearance(self):
        repos = self.load(CORPUS)
        self.assertEqual([r["name"] for r in repos], ["acme/one", "acme/two"])
        one = repos[0]
        self.assertEqual(one["url"], "https://github.com/acme/one")
        self.assertEqual(one["commit"], "a" * 40)
        self.assertEqual(one["language"], "ts")
        self.assertEqual(one["max_merges"], 2)
        self.assertEqual(one["mode"], "list")
        self.assertEqual(one["slug"], "acme-one")
        self.assertEqual(self.load(CORPUS, only="acme/two")[0]["max_merges"], 1)

    def test_merges_lines(self):
        self.path.write_text(CORPUS)
        r = subprocess.run([sys.executable, "-I", str(HERE / "aggregate.py"), "merges", str(self.path), "acme/one"],
                           capture_output=True, text=True, check=True)
        a, b, c = "a" * 40, "b" * 40, "c" * 40
        self.assertEqual(r.stdout.splitlines(), [f"{a}\t{b}\t{c}\tmerge\t1", f"{b}\t{c}\t{a}\tsquash\t3"])

    def test_bad_entries_are_errors(self):
        for bad in (CORPUS.replace('"' + "a" * 40 + '"', '"abc"', 1),
                    CORPUS.replace("pr = 2\n", "", 1),
                    CORPUS.replace('lang = "ts"\n', "", 1)):
            with self.assertRaises(SystemExit):
                self.load(bad)

    def test_repos_toml_is_history_mode(self):
        self.path.write_text(CONFIG)
        for r in aggregate.load_repos(str(self.path)):
            self.assertEqual(r["mode"], "history")


@unittest.skipUnless(YONK, "no yonk binary (set YONK_BIN or cargo build)")
class RunSh(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="yonk-runsh-test-")
        self.d = Path(self.tmp.name)
        self.src = self.d / "src"
        head = make_repo(self.src)
        self.config = self.d / "repos.toml"
        self.config.write_text(
            f'[[repo]]\nname = "local/one"\nurl = "{self.src.as_uri()}"\ncommit = "{head}"\n'
            f'language = "python"\nmax_merges = 5\n'
        )
        self.work = self.d / "work"

    def tearDown(self):
        self.tmp.cleanup()

    def run_sh(self, *extra):
        out, md = self.d / "results.json", self.d / "results.md"
        r = subprocess.run(
            ["bash", str(HERE / "run.sh"), "--config", str(self.config), "--work", str(self.work),
             "--out", str(out), "--markdown", str(md), "--yonk", YONK, *extra],
            capture_output=True, text=True, env=env_without_tools(),
        )
        return r, out, md

    def test_absent_mergiraf_is_skipped_with_a_note_and_exits_0(self):
        r, out, md = self.run_sh("--tools", "yonk, mergiraf")
        self.assertEqual(r.returncode, 0, r.stderr)
        doc = json.loads(out.read_text())
        info = {t["name"]: t for t in doc["tools"]["tools"]}
        self.assertEqual(info["mergiraf"]["status"], "skipped")
        self.assertIn("mergiraf is not installed", info["mergiraf"]["note"])
        self.assertEqual(info["yonk"]["status"], "ok")
        self.assertEqual(doc["repos"][0]["status"], "ok")
        self.assertEqual(doc["tools"]["repos"][0]["runs"]["mergiraf"]["status"], "skipped")
        self.assertEqual(doc["tools"]["totals"]["yonk"]["repos_run"], 1)
        self.assertIn("mergiraf: skipped (mergiraf is not installed", md.read_text())
        self.assertFalse(list(self.work.glob("*@mergiraf.*")))

    def test_a_driver_tool_runs_through_yonk_bench_driver(self):
        # A stand-in mergiraf that never merges: every routed file stays
        # conflicted, so it removes nothing.
        fake = self.d / "bin" / "mergiraf"
        fake.parent.mkdir()
        fake.write_text("#!/bin/sh\n[ \"$1\" = --version ] && { echo mergiraf 0.0-test; exit 0; }\nexit 1\n")
        fake.chmod(0o755)
        r, out, md = self.run_sh("--tools", "git,yonk,mergiraf", "--mergiraf", str(fake))
        self.assertEqual(r.returncode, 0, r.stderr)
        doc = json.loads(out.read_text())
        runs = doc["tools"]["repos"][0]["runs"]
        self.assertEqual(runs["mergiraf"]["status"], "ok", runs["mergiraf"])
        self.assertEqual(runs["yonk"]["status"], "ok")
        y, m = runs["yonk"]["counts"], runs["mergiraf"]["counts"]
        self.assertEqual(y["git_conflicts"], m["git_conflicts"])
        self.assertGreaterEqual(y["git_conflicts"], 1)
        self.assertEqual(y["conflicts_removed"], y["git_conflicts"])
        self.assertEqual(m["conflicts_removed"], 0)
        self.assertEqual(m["driver_errors"], 0)
        # Both tools split their removals by file kind.
        for name, counts in (("yonk", y), ("mergiraf", m)):
            for split in (counts["by_kind"], doc["tools"]["totals"][name]["by_kind"]):
                self.assertEqual(sum(k["removed"] for k in split.values()), counts["conflicts_removed"])
                self.assertEqual(sum(k["git_conflicts"] for k in split.values()), counts["git_conflicts"])
        bench = json.loads((self.work / "local-one@mergiraf.bench.json").read_text())
        self.assertEqual(bench.get("tool"), "mergiraf")
        self.assertIn("mergiraf 0.0-test", md.read_text())

    def test_rerun_is_offline_after_cloning(self):
        r, _, _ = self.run_sh("--tools", "yonk,mergiraf")
        self.assertEqual(r.returncode, 0, r.stderr)
        shutil.rmtree(self.src)  # the "remote" is gone: a rerun must not fetch
        r, out, _ = self.run_sh("--tools", "yonk,mergiraf")
        self.assertEqual(r.returncode, 0, r.stderr)
        doc = json.loads(out.read_text())
        self.assertEqual(doc["repos"][0]["status"], "ok")
        self.assertEqual(doc["tools"]["totals"]["yonk"]["repos_run"], 1)

    def test_filter_makes_a_partial_clone_that_still_replays(self):
        # bead yonk-wvgu: --filter blob:none for the big corpus repos.
        git(self.src, "config", "uploadpack.allowFilter", "true")
        r, out, _ = self.run_sh("--filter", "blob:none")
        self.assertEqual(r.returncode, 0, r.stderr)
        clone = self.work / "repos" / "local-one"
        promisor = subprocess.run(["git", "-C", str(clone), "config", "remote.origin.promisor"],
                                  capture_output=True, text=True)
        self.assertEqual(promisor.stdout.strip(), "true")
        doc = json.loads(out.read_text())
        repo = doc["repos"][0]
        self.assertEqual(repo["status"], "ok")
        self.assertEqual(repo["merges"], 1)
        self.assertGreaterEqual(repo["git_conflicts"], 1)
        self.assertEqual(repo["removed"], repo["git_conflicts"])


if __name__ == "__main__":
    unittest.main()
