"""Offline tests for bench/verify/run.py:
`python3 -m unittest discover -s bench/verify`.

The end-to-end test builds a small git repo with pytest tests and runs the
benchmark on it through a `path` config (no network). It needs a yonk
binary ($YONK_BIN, else target/release or target/debug) and pytest, and is
skipped without them."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run  # noqa: E402


class Classify(unittest.TestCase):
    def test_test_paths(self):
        for path, want in [
            ("tests/test_a.py", True),
            ("src/pkg/test_a.py", True),
            ("pkg/a_test.py", True),
            ("conftest.py", True),
            ("pkg/a_test.go", True),
            ("pkg/testdata/x.go", True),
            ("src/a.test.ts", True),
            ("src/a.spec.mjs", True),
            ("src/__tests__/a.js", True),
            ("src/a.test-d.ts", True),
            ("src/a.test-prop.ts", True),
            ("src/pkg/a.py", False),
            ("pkg/a.go", False),
            ("src/contest.py", False),
            ("src/latest.ts", False),
            ("src/attest.ts", False),
            ("src/a.testing.ts", False),
        ]:
            self.assertEqual(run.is_test_path(path), want, path)

    def test_classify(self):
        c = run.classify(["src/a.py", "tests/test_a.py", "README.md", "setup.cfg", "b.go", "b_test.go"])
        self.assertEqual(c["src"], ["src/a.py", "b.go"])
        self.assertEqual(c["tests"], ["tests/test_a.py", "b_test.go"])
        self.assertEqual(c["other"], ["README.md", "setup.cfg"])


class Failures(unittest.TestCase):
    def test_pytest_junit(self):
        xml = """<testsuites><testsuite>
          <testcase classname="tests.test_a" name="ok" file="tests/test_a.py"/>
          <testcase classname="tests.test_a" name="bad" file="tests/test_a.py"><failure/></testcase>
          <testcase classname="tests.test_b.TestX" name="err"><error/></testcase>
        </testsuite></testsuites>"""
        self.assertEqual(run.pytest_failures(xml), {"tests/test_a.py", "tests/test_b.py"})

    def test_pytest_junit_garbage(self):
        self.assertEqual(run.pytest_failures("not xml"), set())

    def test_go_output(self):
        out = "ok  \texample.com/m/a\t0.1s\n--- FAIL: TestX (0.00s)\nFAIL\nFAIL\texample.com/m/b\t0.2s\nFAIL\n"
        self.assertEqual(run.go_failures(out), {"example.com/m/b"})

    def test_js_report(self):
        # Jest `--json` and Vitest `json` share this shape: absolute file names.
        with tempfile.TemporaryDirectory() as tmp:
            clone = Path(tmp) / "src"
            report = {
                "testResults": [
                    {"name": str(clone / "src/a.test.ts"), "status": "failed"},
                    {"name": str(clone / "src/b.test.ts"), "status": "passed"},
                    {"name": str(clone / "pkg/c.test-d.ts"), "status": "failed"},
                    {"name": "/elsewhere/d.test.ts", "status": "failed"},
                    {"name": str(clone / "e.test.js"), "status": "pending"},
                    {"status": "failed"},
                    "junk",
                ]
            }
            self.assertEqual(run.js_failures(json.dumps(report), clone), {"src/a.test.ts", "pkg/c.test-d.ts"})
            for garbage in ("not json", "[]", '{"testResults": 3}', "{}"):
                self.assertEqual(run.js_failures(garbage, clone), set(), garbage)

    def test_report_args(self):
        r = Path("/w/report.json")
        self.assertEqual(run.report_args("jest", r), " --json --outputFile=/w/report.json")
        self.assertEqual(run.report_args("vitest", r), " --reporter=default --reporter=json --outputFile.json=/w/report.json")
        self.assertIn("--junitxml=/w/report.json", run.report_args("pytest", r))
        self.assertEqual(run.report_args("go", r), "")
        self.assertEqual(run.report_args("other", r), "")

    def test_uncovered(self):
        sel = {"mode": "selected", "tests": [{"path": "tests/test_a.py"}]}
        self.assertEqual(run.uncovered({"tests/test_a.py", "tests/test_b.py"}, sel, "pytest"), ["tests/test_b.py"])
        self.assertEqual(run.uncovered({"tests/test_b.py"}, {"mode": "full", "tests": []}, "pytest"), [])
        go = {"mode": "selected", "tests": [{"path": "a/x_test.go"}, {"path": "y_test.go"}]}
        self.assertEqual(run.uncovered({"a", "", "b"}, go, "go"), ["b"])
        js = {"mode": "selected", "tests": [{"path": "pkg/src/a.test.ts"}]}
        self.assertEqual(run.uncovered({"pkg/src/a.test.ts", "pkg/src/a.test-d.ts"}, js, "vitest"), ["pkg/src/a.test-d.ts"])


def case(full_ok, verify_ok, full_s=10.0, verify_s=2.0, mode="selected", selected=1, total=4, missed=()):
    return {
        "full": {"passed": full_ok, "seconds": full_s},
        "verify": {"passed": verify_ok, "seconds": verify_s},
        "selection": {"mode": mode, "selected": selected, "total_tests": total},
        "selection_seconds": 0.1,
        "missed_units": list(missed),
    }


class Summary(unittest.TestCase):
    def test_counts_and_time(self):
        cases = [
            case(False, False),  # broken, caught
            case(False, True, missed=["tests/test_b.py"]),  # broken, missed
            case(True, True, mode="full", selected=4),
            case(True, False),  # verify-only failure (flaky)
            {"commit": "x", "skipped": "full suite fails at the base"},
        ]
        s = run.summarize(cases)
        self.assertEqual((s["cases"], s["skipped"], s["broken"], s["caught"], s["missed"]), (4, 1, 2, 1, 1))
        self.assertEqual(s["missed_units"], 1)
        self.assertEqual(s["verify_only_failures"], 1)
        self.assertEqual((s["full_seconds"], s["verify_seconds"], s["saved_pct"]), (40.0, 8.0, 80.0))
        self.assertEqual(s["modes"], {"full": 1, "selected": 3})
        self.assertEqual(s["mean_selected_fraction"], round((0.25 * 3 + 1) / 4, 3))

    def test_empty(self):
        s = run.summarize([])
        self.assertEqual((s["cases"], s["saved_pct"], s["mean_selected_fraction"]), (0, None, None))

    def test_markdown(self):
        res = {
            "repos": [
                {"name": "a", "head": "0123456789abcdef", "summary": run.summarize([case(False, False)])},
                {"name": "b", "error": "clone failed"},
            ],
            "totals": run.summarize([case(False, False)]),
        }
        md = run.markdown(res)
        self.assertIn("| a (`0123456789`) | 1 | 1 | 1 | 0 | 0 | 10.0 | 2.0 | 80% | 5.0x | 1/0/0 | 25% |", md)
        self.assertIn("| b | error: clone failed |", md)
        self.assertIn("| **Total** |", md)

    def test_flaky_counts_and_column(self):
        flake = case(True, True)
        flake["flaky"] = {"exit": 1, "seconds": 10.0, "failing_units": ["tests/test_a.py"]}
        s = run.summarize([flake, case(False, False), case(True, True)])
        self.assertEqual((s["cases"], s["broken"], s["missed"], s["flaky"]), (3, 1, 0, 1))
        md = run.markdown({"repos": [], "totals": s})
        self.assertIn("| **Total** | 3 | 1 | 1 | 0 | 1 | 30.0 |", md)

    def test_verify_flake_is_not_a_verify_only_failure(self):
        # The verify run failed once and passed on its rerun: recorded as a
        # pass, counted under verify_flaky, and in the table's Flaky column.
        flake = case(True, True)
        flake["verify_flaky"] = {"exit": 1, "seconds": 2.0, "failing_units": []}
        full_flake = case(True, True)
        full_flake["flaky"] = {"exit": 1, "seconds": 10.0, "failing_units": []}
        s = run.summarize([flake, full_flake, case(True, False)])
        self.assertEqual((s["verify_only_failures"], s["flaky"], s["verify_flaky"]), (1, 1, 1))
        md = run.markdown({"repos": [], "totals": s})
        self.assertIn("| **Total** | 3 | 0 | 0 | 0 | 2 | 30.0 |", md)

    def test_markdown_of_results_without_flaky(self):
        # Results written before the flaky count still render (as 0).
        s = run.summarize([case(False, False)])
        del s["flaky"], s["verify_flaky"]
        self.assertIn("| **Total** | 1 | 1 | 1 | 0 | 0 | 10.0 |", run.markdown({"repos": [], "totals": s}))

    def test_saved_rounds_to_zero_not_minus_zero(self):
        s = run.summarize([case(True, True, full_s=10.0, verify_s=10.03)])
        md = run.markdown({"repos": [], "totals": s})
        self.assertIn("| 0% |", md)

    def test_speedup_is_pooled_over_all_cases_including_sub_second_suites(self):
        # yonk-e9tv: the G3 number is total full seconds over total verify
        # seconds across every case. A sub-second suite (uuid-like: 0.2 s
        # full, 0.18 s verify) counts, weighted by its seconds, so it barely
        # moves the total; it is neither dropped nor given a repo's equal vote.
        slow = [case(False, False, full_s=300.0, verify_s=60.0)]
        tiny = [case(True, True, full_s=0.2, verify_s=0.18) for _ in range(5)]
        s = run.summarize(slow + tiny)
        self.assertEqual(s["cases"], 6)
        self.assertEqual((s["full_seconds"], s["verify_seconds"]), (301.0, 60.9))
        self.assertEqual(s["speedup"], round(301.0 / 60.9, 2))
        # Not the slow cases alone (dropping the tiny suite) ...
        self.assertNotEqual(s["speedup"], run.speedup(300.0, 60.0))
        # ... and not a mean of per-repo ratios ((5.0 + 1.1) / 2 = 3.05).
        self.assertGreater(s["speedup"], 4.9)
        res = {
            "repos": [
                {"name": "slow", "head": "a" * 12, "summary": run.summarize(slow)},
                {"name": "tiny", "head": "b" * 12, "summary": run.summarize(tiny)},
            ],
            "totals": s,
        }
        md = run.markdown(res)
        self.assertIn("| 300.0 | 60.0 | 80% | 5.0x |", md)
        self.assertIn("| 1.0 | 0.9 | 10% | 1.1x |", md)
        self.assertIn("| **Total** | 6 | 1 | 1 | 0 | 0 | 301.0 | 60.9 | 80% | 4.9x |", md)

    def test_speedup_without_time(self):
        self.assertIsNone(run.speedup(0.0, 0.0))
        self.assertIsNone(run.speedup(10.0, 0.0))
        self.assertIsNone(run.summarize([])["speedup"])
        md = run.markdown({"repos": [], "totals": run.summarize([])})
        self.assertIn("| **Total** | 0 | 0 | 0 | 0 | 0 | 0.0 | 0.0 |  |  |", md)

    def test_speedup_column_of_results_without_the_key(self):
        # Results written before yonk-e9tv have no `speedup`; the column is
        # computed from the seconds.
        s = run.summarize([case(False, False)])
        del s["speedup"]
        self.assertIn("| 10.0 | 2.0 | 80% | 5.0x |", run.markdown({"repos": [], "totals": s}))

    def test_render(self):
        with tempfile.TemporaryDirectory() as tmp:
            res = {"repos": [], "totals": run.summarize([case(False, False)])}
            path = Path(tmp) / "r.json"
            path.write_text(json.dumps(res))
            out = Path(tmp) / "out.md"
            import contextlib, io
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                self.assertEqual(run.main(["--render", str(path)]), 0)
            self.assertEqual(buf.getvalue(), run.markdown(res))


def timed(passed, seconds=5.0, output=""):
    return {"passed": passed, "exit": 0 if passed else 1, "seconds": seconds, "output": output}


class Settle(unittest.TestCase):
    """The full suite's retry: a failure that does not repeat is flaky."""

    def rerun(self, result, units=()):
        calls = []

        def again():
            calls.append(1)
            return result, set(units)

        return again, calls

    def test_pass_is_not_rerun(self):
        again, calls = self.rerun(timed(False))
        r, units, flaky = run.settle(timed(True), set(), again)
        self.assertTrue(r["passed"])
        self.assertIsNone(flaky)
        self.assertEqual(calls, [])

    def test_failure_that_does_not_repeat_is_flaky(self):
        # click test_echo_via_pager[test5-less]: failed once, passed on rerun.
        again, calls = self.rerun(timed(True, seconds=4.0))
        first = timed(False, seconds=6.0, output="FAILED tests/test_utils.py::test_echo_via_pager[test5-less]")
        r, units, flaky = run.settle(first, {"tests/test_utils.py"}, again)
        self.assertEqual(calls, [1])
        self.assertTrue(r["passed"])
        self.assertEqual(r["exit"], 0)
        self.assertEqual(r["seconds"], 4.0, "one suite's time: the passing rerun's")
        self.assertEqual(units, set())
        self.assertEqual(flaky["failing_units"], ["tests/test_utils.py"])
        self.assertEqual((flaky["exit"], flaky["seconds"], flaky["rerun_seconds"]), (1, 6.0, 4.0))
        self.assertIn("test5-less", flaky["tail"])

    def test_failure_that_repeats_is_broken(self):
        again, calls = self.rerun(timed(False, output="second"), {"tests/test_a.py"})
        r, units, flaky = run.settle(timed(False), {"tests/test_a.py", "tests/test_flake.py"}, again)
        self.assertEqual(calls, [1])
        self.assertFalse(r["passed"])
        self.assertIsNone(flaky)
        self.assertEqual(units, {"tests/test_a.py"}, "only the units that failed both times")
        self.assertEqual(r["output"], "second")

    def test_repeat_with_disjoint_units_keeps_all(self):
        again, _ = self.rerun(timed(False), {"b"})
        _, units, _ = run.settle(timed(False), {"a"}, again)
        self.assertEqual(units, {"a", "b"})

    def test_repeat_without_units(self):
        # A timeout or a collection error: no junit units on either run.
        again, _ = self.rerun({"passed": False, "exit": None, "seconds": 9.0, "output": ""})
        r, units, flaky = run.settle({"passed": False, "exit": None, "seconds": 9.0, "output": ""}, set(), again)
        self.assertFalse(r["passed"])
        self.assertEqual((units, flaky), (set(), None))


def find_yonk():
    root = Path(__file__).resolve().parents[2]
    for p in [os.environ.get("YONK_BIN", ""), root / "target/release/yonk", root / "target/debug/yonk"]:
        if p and Path(p).is_file():
            return str(p)
    target = os.environ.get("CARGO_TARGET_DIR")
    if target:
        for sub in ("release", "debug"):
            p = Path(target) / sub / "yonk"
            if p.is_file():
                return str(p)
    return None


def git(repo, *args):
    subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True)


@unittest.skipUnless(find_yonk() and shutil.which("pytest"), "needs a built yonk and pytest")
class Deselect(unittest.TestCase):
    def repo(self, **extra):
        return run.Repo({"name": "r", **extra}, Path("/tmp/x"), "yonk")

    def test_addopts(self):
        r = self.repo(deselect=["t/x.py::f", "t/y.py::g[a b]"], env={"PYTEST_ADDOPTS": "-x"})
        self.assertEqual(
            r.env()["PYTEST_ADDOPTS"],
            "-x --deselect t/x.py::f --deselect 't/y.py::g[a b]' -p no:cacheprovider",
        )

    def test_none(self):
        old = os.environ.copy()
        try:
            os.environ.pop("PYTEST_ADDOPTS", None)
            self.assertEqual(self.repo().env()["PYTEST_ADDOPTS"], "-p no:cacheprovider")
        finally:
            os.environ.clear()
            os.environ.update(old)

    def test_non_pytest_rejected(self):
        with self.assertRaises(ValueError):
            self.repo(framework="go", deselect=["x"])

    def test_real_config(self):
        import tomllib

        cfg = tomllib.loads((Path(run.__file__).parent / "repos.toml").read_text())
        [click] = [r for r in cfg["repo"] if r["name"] == "click"]
        self.assertIn("tests/test_utils.py::test_echo_via_pager", click["deselect"])


class EndToEnd(unittest.TestCase):
    """A two-module repo whose last commit adds `mul` with its test: the
    revert case breaks `tests/test_calc.py` only, and verify must catch it
    while selecting 1 of 2 test files."""

    def test_revert_case_is_caught(self):
        self.revert_case()

    def test_deselect_both_sides(self):
        self.revert_case(deselect=True)

    def test_without_deselect_base_fails(self):
        self.revert_case(bad_test=True)

    def revert_case(self, deselect=False, bad_test=False):
        bad = bad_test or deselect
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            repo = tmp / "fixture"
            (repo / "tests").mkdir(parents=True)
            git(repo, "init", "-q", "-b", "main")
            git(repo, "config", "user.email", "bench@example.com")
            git(repo, "config", "user.name", "bench")
            (repo / "calc.py").write_text("def add(a, b):\n    return a + b\n")
            (repo / "other.py").write_text("def hello():\n    return 'hi'\n")
            pager = "\n\ndef test_echo_via_pager():\n    assert False\n" if bad else ""
            (repo / "tests/test_calc.py").write_text("from calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n" + pager)
            (repo / "tests/test_other.py").write_text("from other import hello\n\ndef test_hello():\n    assert hello() == 'hi'\n")
            git(repo, "add", "-A")
            git(repo, "commit", "-q", "-m", "base")
            with open(repo / "calc.py", "a") as f:
                f.write("\n\ndef mul(a, b):\n    return a * b\n")
            (repo / "tests/test_calc.py").write_text(
                "from calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n\n"
                "def test_mul():\n    from calc import mul\n    assert mul(2, 3) == 6\n" + pager
            )
            git(repo, "commit", "-q", "-am", "add mul")
            config = tmp / "repos.toml"
            config.write_text(
                "[[repo]]\n"
                'name = "fixture"\n'
                f'path = "{repo}"\n'
                'head = "main"\n'
                'framework = "pytest"\n'
                'full_cmd = "python3 -m pytest -q"\n'
                'env = { PYTHONPATH = "{clone}" }\n'
                + ('deselect = ["tests/test_calc.py::test_echo_via_pager"]\n' if deselect else "")
                + "cases = 5\n"
            )
            out = tmp / "out.json"
            md = tmp / "out.md"
            code = run.main(
                ["--config", str(config), "--work", str(tmp / "work"), "--yonk", find_yonk(),
                 "--out", str(out), "--markdown", str(md)]
            )
            self.assertEqual(code, 0)
            res = json.loads(out.read_text())
            repo_res = res["repos"][0]
            self.assertNotIn("error", repo_res, repo_res.get("error"))
            [c] = repo_res["cases"]
            if bad_test and not deselect:
                self.assertEqual(c["skipped"], "full suite fails at the base")
                return
            if deselect:
                self.assertEqual(repo_res["deselect"], ["tests/test_calc.py::test_echo_via_pager"])
            self.assertNotIn("skipped", c, c)
            self.assertEqual(c["src_files"], ["calc.py"])
            self.assertFalse(c["full"]["passed"])
            self.assertFalse(c["verify"]["passed"])
            self.assertEqual(c["failing_units"], ["tests/test_calc.py"])
            self.assertEqual(c["missed_units"], [])
            self.assertEqual(c["selection"]["mode"], "selected")
            self.assertEqual((c["selection"]["selected"], c["selection"]["total_tests"]), (1, 2))
            t = res["totals"]
            self.assertEqual((t["cases"], t["broken"], t["caught"], t["missed"]), (1, 1, 1, 0))
            self.assertIn("| **Total** | 1 | 1 | 1 | 0 |", md.read_text())
            self.assertFalse((tmp / "work" / "fixture").exists(), "clone not cleaned up")

    def test_commit_kind_case_is_caught(self):
        """`--kind commit`: the last commit breaks `add` and touches no test,
        so the base is its parent (green) and the commit as landed breaks
        `tests/test_calc.py` only."""
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            repo = tmp / "fixture"
            (repo / "tests").mkdir(parents=True)
            git(repo, "init", "-q", "-b", "main")
            git(repo, "config", "user.email", "bench@example.com")
            git(repo, "config", "user.name", "bench")
            (repo / "calc.py").write_text("def add(a, b):\n    return a + b\n")
            (repo / "other.py").write_text("def hello():\n    return 'hi'\n")
            (repo / "tests/test_calc.py").write_text("from calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n")
            (repo / "tests/test_other.py").write_text("from other import hello\n\ndef test_hello():\n    assert hello() == 'hi'\n")
            git(repo, "add", "-A")
            git(repo, "commit", "-q", "-m", "base")
            (repo / "calc.py").write_text("def add(a, b):\n    return a - b\n")
            git(repo, "commit", "-q", "-am", "break add")
            parent = subprocess.run(["git", "rev-parse", "HEAD^"], cwd=repo, capture_output=True, text=True).stdout.strip()
            config = tmp / "repos.toml"
            config.write_text(
                "[[repo]]\n"
                'name = "fixture"\n'
                f'path = "{repo}"\n'
                'head = "main"\n'
                'framework = "pytest"\n'
                'full_cmd = "python3 -m pytest -q"\n'
                'env = { PYTHONPATH = "{clone}" }\n'
                "cases = 5\n"
            )
            out = tmp / "out.json"
            code = run.main(
                ["--config", str(config), "--work", str(tmp / "work"), "--yonk", find_yonk(),
                 "--kind", "commit", "--out", str(out), "--markdown", str(tmp / "out.md")]
            )
            self.assertEqual(code, 0)
            res = json.loads(out.read_text())
            self.assertEqual(res["kind"], "commit")
            [c] = res["repos"][0]["cases"]
            self.assertNotIn("skipped", c, c)
            self.assertEqual((c["kind"], c["base"]), ("commit", parent))
            self.assertTrue(c["base_full"]["passed"])
            self.assertFalse(c["full"]["passed"])
            self.assertFalse(c["verify"]["passed"])
            self.assertEqual(c["failing_units"], ["tests/test_calc.py"])
            self.assertEqual(c["missed_units"], [])
            self.assertEqual((c["selection"]["selected"], c["selection"]["total_tests"]), (1, 2))
            t = res["totals"]
            self.assertEqual((t["cases"], t["broken"], t["caught"], t["missed"]), (1, 1, 1, 0))

    def test_flaky_full_suite_is_not_broken(self):
        """A test that fails only on its second run (the working tree's full
        suite) and passes on the rerun: the case is flaky, not broken."""
        c, t = self.run_flaky_fixture(fail_on=2)
        self.assertTrue(c["full"]["passed"])
        self.assertEqual(c["flaky"]["failing_units"], ["tests/test_flaky.py"])
        self.assertNotIn("base_flaky", c)
        self.assertEqual(c["failing_units"], [])
        self.assertEqual((t["cases"], t["broken"], t["missed"], t["flaky"]), (1, 0, 0, 1))

    def test_flaky_base_does_not_skip_the_case(self):
        """A test that fails only on its first run (the base's full suite):
        the base counts as green and the case runs."""
        c, t = self.run_flaky_fixture(fail_on=1)
        self.assertTrue(c["base_full"]["passed"])
        self.assertEqual(c["base_flaky"]["failing_units"], ["tests/test_flaky.py"])
        self.assertTrue(c["full"]["passed"])
        self.assertNotIn("flaky", c)
        self.assertEqual((t["cases"], t["skipped"], t["broken"], t["flaky"]), (1, 0, 0, 0))

    def test_flaky_verify_run_is_not_a_verify_only_failure(self):
        """A selected test that fails only on its third run (the first
        `yonk verify` run) and passes on verify's rerun: verify passes, the
        flake is kept under verify_flaky, and nothing counts as a
        verify-only failure."""
        c, t = self.run_flaky_fixture(fail_on=3, uses_calc=True)
        self.assertTrue(c["full"]["passed"])
        self.assertNotIn("flaky", c)
        self.assertTrue(c["verify"]["passed"], c)
        self.assertIn("tests/test_flaky.py", c["selection"]["tests"])
        self.assertEqual(c["verify_flaky"]["exit"], 1)
        self.assertIn("test_sometimes", c["verify_flaky"]["tail"])
        self.assertNotIn("verify_tail", c)
        self.assertEqual((t["broken"], t["verify_only_failures"], t["flaky"], t["verify_flaky"]), (0, 0, 0, 1))

    def run_flaky_fixture(self, fail_on, uses_calc=False):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            repo = tmp / "fixture"
            (repo / "tests").mkdir(parents=True)
            git(repo, "init", "-q", "-b", "main")
            git(repo, "config", "user.email", "bench@example.com")
            git(repo, "config", "user.name", "bench")
            (repo / "calc.py").write_text("def add(a, b):\n    return a + b\n")
            (repo / "tests/test_calc.py").write_text("from calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n")
            # Counts its runs in a file outside the clone; fails on run FLAKE_ON only.
            (repo / "tests/test_flaky.py").write_text(
                ("from calc import add\n" if uses_calc else "")
                + "import os\n\n"
                "def test_sometimes():\n"
                "    path = os.environ['FLAKE_COUNTER']\n"
                "    n = int(open(path).read()) + 1 if os.path.exists(path) else 1\n"
                "    open(path, 'w').write(str(n))\n"
                "    assert n != int(os.environ['FLAKE_ON'])\n"
                + ("    assert add(1, 1) == 2\n" if uses_calc else "")
            )
            git(repo, "add", "-A")
            git(repo, "commit", "-q", "-m", "base")
            (repo / "calc.py").write_text("def add(a, b):\n    # sum\n    return a + b\n")
            git(repo, "commit", "-q", "-am", "comment")
            config = tmp / "repos.toml"
            config.write_text(
                "[[repo]]\n"
                'name = "fixture"\n'
                f'path = "{repo}"\n'
                'head = "main"\n'
                'framework = "pytest"\n'
                'full_cmd = "python3 -m pytest -q"\n'
                f'env = {{ PYTHONPATH = "{{clone}}", FLAKE_COUNTER = "{tmp / "count"}", FLAKE_ON = "{fail_on}" }}\n'
                "cases = 1\n"
            )
            out = tmp / "out.json"
            code = run.main(
                ["--config", str(config), "--work", str(tmp / "work"), "--yonk", find_yonk(),
                 "--out", str(out), "--markdown", str(tmp / "out.md")]
            )
            self.assertEqual(code, 0)
            res = json.loads(out.read_text())
            [c] = res["repos"][0]["cases"]
            self.assertNotIn("skipped", c, c)
            return c, res["totals"]


@unittest.skipUnless(find_yonk() and shutil.which("pytest"), "needs a built yonk and pytest")
class EndToEndBuild(unittest.TestCase):
    """Per-case build output (bead yonk-ny3w). `tests/test_built.py` checks
    that the ignored `build/` holds copies of `calc.py` and `data.txt` from
    the tree under test, like remeda's `test/size.test.ts` checks `dist/`.
    The newest commit changes only `data.txt`, so the one revert case has
    its base one commit behind head: built once at head, its base is red."""

    def run_fixture(self, build: str):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            repo = tmp / "fixture"
            (repo / "tests").mkdir(parents=True)
            git(repo, "init", "-q", "-b", "main")
            git(repo, "config", "user.email", "bench@example.com")
            git(repo, "config", "user.name", "bench")
            (repo / ".gitignore").write_text("build/\n")
            (repo / "data.txt").write_text("v1\n")
            (repo / "calc.py").write_text("def add(a, b):\n    return a + b\n")
            (repo / "tests/test_calc.py").write_text("from calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n")
            (repo / "tests/test_built.py").write_text(
                "from pathlib import Path\n\n"
                "def test_build_is_current():\n"
                "    for f in ('calc.py', 'data.txt'):\n"
                "        assert Path('build', f).read_text() == Path(f).read_text(), f\n"
            )
            git(repo, "add", "-A")
            git(repo, "commit", "-q", "-m", "base")
            with open(repo / "calc.py", "a") as f:
                f.write("\n\ndef mul(a, b):\n    return a * b\n")
            with open(repo / "tests/test_calc.py", "a") as f:
                f.write("\n\ndef test_mul():\n    from calc import mul\n    assert mul(2, 3) == 6\n")
            git(repo, "commit", "-q", "-am", "add mul")
            (repo / "data.txt").write_text("v2\n")
            git(repo, "commit", "-q", "-am", "data only")
            copy = "mkdir -p build && cp calc.py data.txt build/"
            config = tmp / "repos.toml"
            config.write_text(
                "[[repo]]\n"
                'name = "fixture"\n'
                f'path = "{repo}"\n'
                'head = "main"\n'
                'framework = "pytest"\n'
                'full_cmd = "python3 -m pytest -q"\n'
                'env = { PYTHONPATH = "{clone}" }\n'
                f'setup = ["{copy}"]\n'
                + (f'build = ["{build}"]\n' if build else "")
                + "cases = 1\n"
            )
            out = tmp / "out.json"
            code = run.main(
                ["--config", str(config), "--work", str(tmp / "work"), "--yonk", find_yonk(),
                 "--out", str(out), "--markdown", str(tmp / "out.md")]
            )
            self.assertEqual(code, 0)
            res = json.loads(out.read_text())
            self.assertNotIn("error", res["repos"][0], res["repos"][0].get("error"))
            [c] = res["repos"][0]["cases"]
            return c, res["totals"]

    def test_without_build_the_base_is_red(self):
        """The bug: output built once at head makes an older base red."""
        c, t = self.run_fixture(build="")
        self.assertEqual(c["skipped"], "full suite fails at the base")
        self.assertEqual((t["cases"], t["skipped"]), (0, 1))

    def test_build_runs_at_base_and_on_the_working_tree(self):
        """Rebuilt at the base, the base is green; rebuilt again on the
        working tree (calc.py reverted), only the real break fails."""
        c, t = self.run_fixture(build="mkdir -p build && cp calc.py data.txt build/")
        self.assertNotIn("skipped", c, c)
        self.assertTrue(c["base_full"]["passed"])
        self.assertFalse(c["full"]["passed"])
        self.assertFalse(c["verify"]["passed"])
        self.assertEqual(c["failing_units"], ["tests/test_calc.py"])
        self.assertEqual(c["missed_units"], [])
        self.assertEqual((t["cases"], t["broken"], t["caught"], t["missed"]), (1, 1, 1, 0))

    def test_failing_build_skips_the_case(self):
        c, t = self.run_fixture(build="echo no compiler >&2; exit 3")
        self.assertEqual(c["skipped"], "build fails at the base")
        self.assertIn("no compiler", c["base_tail"])
        self.assertEqual((t["cases"], t["skipped"]), (0, 1))

    def test_build_failing_only_on_the_working_tree_skips_the_case(self):
        """The reverted calc.py has no `mul`; a build that needs it fails
        there, and the case is skipped instead of run on stale output."""
        c, t = self.run_fixture(build="grep -q mul calc.py && mkdir -p build && cp calc.py data.txt build/")
        self.assertEqual(c["skipped"], "build fails on the working tree")
        self.assertTrue(c["base_full"]["passed"])
        self.assertIn("grep -q mul", c["build_tail"])
        self.assertEqual((t["cases"], t["skipped"]), (0, 1))


# A stand-in for Jest, installed as `node_modules/.bin/jest` so that both the
# full run (`npx --no-install jest`) and `yonk verify` (`npx --no-install jest
# --runTestsByPath ...`) use it: it runs each `*.test.js` (all of them when
# no path is given), with a global `test`, and writes Jest's `--json` report.
FAKE_JEST = r"""#!/usr/bin/env node
const fs = require("fs"), path = require("path");
let out = null, files = [];
for (const a of process.argv.slice(2)) {
  if (a.startsWith("--outputFile=")) out = a.slice("--outputFile=".length);
  else if (!a.startsWith("--")) files.push(path.resolve(a));
}
const walk = (d) => fs.readdirSync(d, { withFileTypes: true }).flatMap((e) =>
  e.name === "node_modules" || e.name.startsWith(".") ? [] :
  e.isDirectory() ? walk(path.join(d, e.name)) :
  e.name.endsWith(".test.js") ? [path.join(d, e.name)] : []);
if (!files.length) files = walk(process.cwd());
const testResults = files.sort().map((name) => {
  let ok = true;
  global.test = (_, fn) => { try { fn(); } catch (e) { ok = false; console.error(String(e)); } };
  try { require(name); } catch (e) { ok = false; console.error(String(e)); }
  return { name, status: ok ? "passed" : "failed" };
});
if (out) fs.writeFileSync(out, JSON.stringify({ testResults }));
process.exit(testResults.every((r) => r.status === "passed") ? 0 : 1);
"""


@unittest.skipUnless(find_yonk() and shutil.which("npx") and shutil.which("node"), "needs a built yonk, node and npx")
class EndToEndJest(unittest.TestCase):
    """The revert fixture in JavaScript under a Jest stand-in: the failing
    test file comes from the full run's `--json` report and verify selects
    1 of 2 test files."""

    def test_revert_case_is_caught(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            repo = tmp / "fixture"
            (repo / "src").mkdir(parents=True)
            git(repo, "init", "-q", "-b", "main")
            git(repo, "config", "user.email", "bench@example.com")
            git(repo, "config", "user.name", "bench")
            (repo / "package.json").write_text('{ "name": "fixture", "devDependencies": { "jest": "*" } }\n')
            (repo / "src/calc.js").write_text("exports.add = (a, b) => a + b;\n")
            (repo / "src/other.js").write_text("exports.hello = () => 'hi';\n")
            (repo / "src/calc.test.js").write_text(
                "const { add } = require('./calc');\n"
                "test('add', () => { if (add(1, 2) !== 3) throw new Error('add'); });\n"
            )
            (repo / "src/other.test.js").write_text(
                "const { hello } = require('./other');\n"
                "test('hello', () => { if (hello() !== 'hi') throw new Error('hello'); });\n"
            )
            git(repo, "add", "-A")
            git(repo, "commit", "-q", "-m", "base")
            (repo / "src/calc.js").write_text("exports.add = (a, b) => a + b;\nexports.mul = (a, b) => a * b;\n")
            with open(repo / "src/calc.test.js", "a") as f:
                f.write("test('mul', () => { if (require('./calc').mul(2, 3) !== 6) throw new Error('mul'); });\n")
            git(repo, "commit", "-q", "-am", "add mul")
            fake = tmp / "fake-jest.js"
            fake.write_text(FAKE_JEST)
            config = tmp / "repos.toml"
            config.write_text(
                "[[repo]]\n"
                'name = "fixture"\n'
                f'path = "{repo}"\n'
                'head = "main"\n'
                'framework = "jest"\n'
                'full_cmd = "npx --no-install jest"\n'
                f'setup = ["mkdir -p node_modules/.bin && cp {fake} node_modules/.bin/jest && chmod +x node_modules/.bin/jest"]\n'
                "cases = 5\n"
            )
            out = tmp / "out.json"
            code = run.main(
                ["--config", str(config), "--work", str(tmp / "work"), "--yonk", find_yonk(),
                 "--out", str(out), "--markdown", str(tmp / "out.md")]
            )
            self.assertEqual(code, 0)
            res = json.loads(out.read_text())
            repo_res = res["repos"][0]
            self.assertNotIn("error", repo_res, repo_res.get("error"))
            [c] = repo_res["cases"]
            self.assertNotIn("skipped", c, c)
            self.assertEqual(c["src_files"], ["src/calc.js"])
            self.assertFalse(c["full"]["passed"])
            self.assertFalse(c["verify"]["passed"])
            self.assertEqual(c["failing_units"], ["src/calc.test.js"])
            self.assertEqual(c["missed_units"], [])
            self.assertEqual(c["selection"]["mode"], "selected")
            self.assertEqual(c["selection"]["tests"], ["src/calc.test.js"])
            self.assertEqual((c["selection"]["selected"], c["selection"]["total_tests"]), (1, 2))


if __name__ == "__main__":
    unittest.main()
