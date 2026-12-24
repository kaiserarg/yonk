"""Offline tests for bench/verify/mutants.py:
`python3 -m unittest discover -s bench/verify`.

The end-to-end tests build a small git repo and run the benchmark on it with
stub selectors (no network, no yonk). They need pytest and are skipped
without it."""

import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import mutants  # noqa: E402

HERE = Path(__file__).resolve().parent
HAS_PYTEST = importlib.util.find_spec("pytest") is not None
mutants.STABILITY_RUNS = 2  # enough here; the benchmark's 20 would be slow
OPTS = {"seed": 0, "bugs": 2, "max_tries": 50, "astgraph": "0"}


def bugs(src: str) -> list[tuple[str, str]]:
    raw = src.encode()
    return [(s["kind"], (mutants.apply_site(raw, s) or b"INVALID").decode()) for s in mutants.sites(raw)]


class Sites(unittest.TestCase):
    def test_each_kind(self):
        for src, kind, want in [
            ("a == b\n", "compare", "a != b\n"),
            ("a != b\n", "compare", "a == b\n"),
            ("a < b\n", "compare", "a >= b\n"),
            ("a >= b\n", "compare", "a < b\n"),
            ("a > b\n", "compare", "a <= b\n"),
            ("a <= b\n", "compare", "a > b\n"),
            ("a is b\n", "compare", "a is not b\n"),
            ("a is not b\n", "compare", "a is b\n"),
            ("a in b\n", "compare", "a not in b\n"),
            ("a not in b\n", "compare", "a in b\n"),
            ("a + b\n", "arithmetic", "a - b\n"),
            ("a - b\n", "arithmetic", "a + b\n"),
            ("a += 1\n", "arithmetic", "a -= 1\n"),
            ("a -= 1\n", "arithmetic", "a += 1\n"),
            ("if a:\n    pass\n", "condition", "if not (a):\n    pass\n"),
            ("while a and b:\n    pass\n", "condition", "while not (a and b):\n    pass\n"),
            ("x = 1 if a else 2\n", "condition", "x = 1 if not (a) else 2\n"),
            ("def f():\n    return True\n", "constant", "def f():\n    return False\n"),
            ("def f():\n    return 1\n", "constant", "def f():\n    return 2\n"),
            ("def f():\n    return 'a'\n", "constant", 'def f():\n    return ""\n'),
            ("def f():\n    return ''\n", "constant", 'def f():\n    return "x"\n'),
            # Columns are bytes in `ast` and characters in `tokenize`.
            ("x = 'é→' == b\n", "compare", "x = 'é→' != b\n"),
            ("é = 'ü'; y = é + 1\n", "arithmetic", "é = 'ü'; y = é - 1\n"),
            # Parentheses, comments and newlines between the operands.
            ("x = ((a)  # ==, not !=\n     == (b))\n", "compare", "x = ((a)  # ==, not !=\n     != (b))\n"),
            ("x = (a  # not in\n  not  in b)\n", "compare", "x = (a  # not in\n  in b)\n"),
        ]:
            with self.subTest(src):
                self.assertEqual(bugs(src), [(kind, want)])

    def test_passed_over(self):
        for src in [
            "a < b < c\n",
            "a * b\n",
            "def f():\n    return None\n",
            "if TYPE_CHECKING:\n    x = a + b\n",
            "if t.TYPE_CHECKING:\n    x = a + b\n",
            "if __name__ == '__main__':\n    x = a + b\n",
        ]:
            with self.subTest(src):
                self.assertEqual(bugs(src), [])

    def test_else_of_type_checking_is_code(self):
        self.assertEqual(len(bugs("if TYPE_CHECKING:\n    x = a + b\nelse:\n    x = a - b\n")), 1)

    def test_lone_comparison_is_one_bug(self):
        self.assertEqual([k for k, _ in bugs("if a == b:\n    pass\n")], ["compare"])

    def test_no_change_or_broken_code_is_rejected(self):
        self.assertIsNone(mutants.apply_site(b"a + b\n", {"start": 2, "end": 3, "new": "+ "}))
        self.assertIsNone(mutants.apply_site(b"a + b\n", {"start": 2, "end": 3, "new": "+ )"}))


def git_repo(root: Path, files: dict) -> Path:
    for name, text in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_text(text)
    for cmd in (["init", "-q"], ["add", "-A"], ["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "x"]):
        subprocess.run(["git", *cmd], cwd=root, check=True)
    return root


def only_files(*files):
    return lambda repo: mutants.Selection("selected", None, lambda u: mutants.unit_file(u) in files)


class Local(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)

    def cfg(self, files: dict) -> dict:
        path = git_repo(self.tmp / "origin", {"conftest.py": "", **files})
        return {"name": "demo", "path": str(path), "package": "pkg", "pytest": f"{sys.executable} -m pytest"}

    def run_repo(self, files, selectors, **opts):
        return mutants.run_repo(self.cfg(files), {**OPTS, **opts}, selectors, self.tmp / "work", "yonk", workers=2)

    def clone(self, files, yonk="yonk") -> mutants.Clone:
        c = mutants.Clone(self.cfg(files), self.tmp / "work", yonk)
        c.prepare()
        return c


# `one` and `two` are tested, `three` is not.
DEMO = {
    "pkg/__init__.py": "",
    "pkg/one.py": "def one(a, b):\n    return a + b\n",
    "pkg/two.py": "def two(a, b):\n    return a - b\n",
    "pkg/three.py": "def three(a, b):\n    return a == b\n",
    "tests/test_one.py": "import time\nfrom pkg.one import one\ndef test_one():\n    time.sleep(0.1)\n    assert one(1, 2) == 3\n",
    "tests/test_two.py": "import time\nfrom pkg.two import two\ndef test_two():\n    time.sleep(0.3)\n    assert two(1, 2) == -1\n",
}


@unittest.skipUnless(HAS_PYTEST, "needs pytest")
class EndToEnd(Local):
    def test_one_caught_one_missed(self):
        # Three sites and a target of three: every one is tried.
        r = self.run_repo(DEMO, {"yonk": only_files("tests/test_one.py"), "astgraph": lambda _: mutants.Selection("full", "x", lambda u: True)}, bugs=3)
        self.assertNotIn("error", r)
        self.assertEqual(r["outcomes"], {"detected": 2, "survived": 1})
        by_file = {b["file"]: b for b in r["bugs"]}
        self.assertEqual(by_file["pkg/one.py"]["tools"]["yonk"]["missed"], [])
        two = by_file["pkg/two.py"]
        self.assertEqual(two["tools"]["yonk"]["missed"], ["tests/test_two.py::test_two"])
        self.assertEqual(two["fails_alone"], {"tests/test_two.py::test_two": True})
        self.assertEqual((two["before"], two["after"]), ("return a - b", "return a + b"))
        self.assertEqual(two["failing_by_file"], {"tests/test_two.py": 1})
        self.assertEqual(r["clean"]["tests"], 2)

        y = mutants.tool_totals([r], "yonk")
        self.assertEqual((y["caught"], y["missed"]), (1, 1))
        self.assertAlmostEqual(y["skipped"], 0.75, delta=0.1)
        self.assertEqual(mutants.tool_totals([r], "astgraph"), {"caught": 2, "missed": 0, "skipped": 0.0})

        # The table comes back from the saved JSON.
        out = self.tmp / "out.json"
        mutants.save(out, {"expected": ["demo", "gone"], "repos": [r]})
        text = subprocess.run([sys.executable, "-I", str(HERE / "mutants.py"), "--render", str(out)], capture_output=True, text=True, check=True).stdout
        self.assertIn(f"| demo (`{r['head'][:10]}`) | 2 | 2 | 1 | 1 | ", text)
        self.assertIn("| gone | none: not run |", text)
        self.assertIn("| **Total** | 2 | 2 | 1 | 1 | ", text)

    def test_same_seed_same_order(self):
        clone = self.cfg(DEMO)["path"]
        orders = [mutants.ordered_sites(Path(clone), "pkg", seed, "demo") for seed in (0, 0, 1, 2, 3)]
        self.assertEqual(len(orders[0]), 3)
        self.assertEqual(orders[0], orders[1])
        self.assertTrue(any(o != orders[0] for o in orders[2:]))

    def test_flaky_test_is_left_out(self):
        # Fails on every run after the third: the clean runs pass, then the
        # run with the bug and the rerun without it both fail.
        count = self.tmp / "count"
        flaky = f"def test_flaky():\n    with open({str(count)!r}, 'a+') as f:\n        f.write('x'); f.seek(0)\n        assert len(f.read()) <= 3\n"
        files = {**DEMO, "tests/test_flaky.py": flaky}
        with mock.patch.object(mutants, "STABILITY_RUNS", 0):
            r = mutants.run_repo(self.cfg(files), {**OPTS, "bugs": 3}, {"yonk": only_files("tests/test_one.py", "tests/test_two.py")}, self.tmp / "work", "yonk")
        self.assertNotIn("error", r)
        self.assertEqual(r["outcomes"], {"detected": 2, "flaky": 1})
        for b in r["bugs"]:
            self.assertEqual(b["flaky"], ["tests/test_flaky.py::test_flaky"])
            self.assertEqual((b["failing"], b["tools"]["yonk"]["missed"]), (1, []))

    def test_intermittent_test_is_left_out_of_the_repo(self):
        # Passes the first three clean runs, then fails every other run, so a
        # rerun after a failure passes: only the stability runs show it.
        count = self.tmp / "count"
        flaky = f"def test_race():\n    with open({str(count)!r}, 'a+') as f:\n        f.write('x'); f.seek(0)\n        n = len(f.read())\n    assert n <= 3 or n % 2\n"
        filler = "".join(f"def test_{i}(): pass\n" for i in range(20))  # under the 5% limit
        files = {**DEMO, "tests/test_race.py": flaky, "tests/test_filler.py": filler}
        with mock.patch.object(mutants, "STABILITY_RUNS", 4):
            r = mutants.run_repo(self.cfg(files), {**OPTS, "bugs": 3}, {"yonk": only_files()}, self.tmp / "work", "yonk")
        self.assertNotIn("error", r)
        race = "tests/test_race.py::test_race"
        self.assertEqual((r["clean"]["excluded"], r["clean"]["stability_failures"]), ([race], {race: 2}))
        self.assertEqual(r["outcomes"], {"detected": 2, "survived": 1})
        self.assertTrue(all(b["failing"] == 1 and b["flaky"] == [] for b in r["bugs"]))

    def test_failing_clean_tests_are_an_error(self):
        r = self.run_repo({**DEMO, "tests/test_bad.py": "def test_bad():\n    assert False\n"}, {})
        self.assertIn("1 of 3 tests fail", r["error"])

    def test_file_that_does_not_collect_counts_once(self):
        files = {
            "pkg/__init__.py": "",
            "pkg/a.py": "def f():\n    return 1\nassert f() == 1\n",
            "tests/test_a.py": "import pkg.a\ndef test_x(): pass\ndef test_y(): pass\n",
            "tests/test_b.py": "def test_b(): pass\n",
        }
        r = self.run_repo(files, {"yonk": only_files("tests/test_b.py")})
        self.assertEqual(len(r["bugs"]), 2, r)
        for b in r["bugs"]:
            self.assertEqual((b["failing"], b["tools"]["yonk"]["missed"]), (1, ["tests/test_a.py"]))
            self.assertEqual(b["fails_alone"], {"tests/test_a.py": True})

    def test_hanging_bug_is_killed_and_discarded(self):
        pid = self.tmp / "pid"
        files = {
            "pkg/__init__.py": "",
            "pkg/a.py": "import subprocess\ndef f(stop):\n    if stop:\n        return\n"
            f"    p = subprocess.Popen(['sleep', '300'])\n    open({str(pid)!r}, 'w').write(str(p.pid))\n    p.wait()\n",
            "tests/test_a.py": "from pkg.a import f\ndef test_f():\n    f([1])\n",
        }
        with mock.patch.object(mutants, "MIN_TIMEOUT", 5):
            r = self.run_repo(files, {})
        self.assertEqual(r["outcomes"], {"discarded: timeout": 1})
        self.assertEqual(r["error"], "no bug made a test fail")
        for _ in range(50):  # the child the test started is gone as well
            try:
                state = Path(f"/proc/{pid.read_text()}/stat").read_text().rsplit(")", 1)[1].split()[0]
            except FileNotFoundError:
                break
            if state == "Z":
                break
            time.sleep(0.1)
        else:
            self.fail("the hanging child outlived the run")

    def test_missing_astgraph_raises(self):
        c = self.clone(DEMO)
        report = {"collected": [], "selected": [], "errors": [], "failed": [], "seconds": {}, "astgraph": None}
        with mock.patch.object(mutants, "pytest_run", return_value={"status": "ok", "report": report}):
            with self.assertRaisesRegex(RuntimeError, "did not run"):
                mutants.select_astgraph(c)
        # Without the plugin installed pytest rejects the option.
        c.cfg["pytest"] += " -p no:astgraph"
        if importlib.util.find_spec("pytest_astgraph") is None:
            with self.assertRaises(RuntimeError):
                mutants.select_astgraph(c)


class Selectors(Local):
    def yonk(self, script: str):
        stub = self.tmp / "yonk"
        stub.write_text("#!/bin/sh\n" + script)
        stub.chmod(0o755)
        return mutants.select_yonk(self.clone(DEMO, str(stub)))

    def test_yonk_modes(self):
        for mode, want in [("full", [True, True]), ("none", [False, False]), ("selected", [True, False])]:
            with self.subTest(mode), tempfile.TemporaryDirectory() as t:
                self.tmp = Path(t)
                plan = json.dumps({"mode": mode, "reason": None, "tests": [{"path": "tests/test_one.py"}]})
                s = self.yonk(f"echo '{plan}'\n")
                self.assertEqual([s.covers("tests/test_one.py::test_one"), s.covers("tests/test_two.py")], want)

    def test_yonk_failure_is_never_covered(self):
        for script in ["echo '{}'\n", "echo nonsense\n", "echo '[]'\n", "exit 1\n", """echo '{"mode": "maybe", "tests": []}'\n"""]:
            with self.subTest(script), tempfile.TemporaryDirectory() as t:
                self.tmp = Path(t)
                with self.assertRaises(RuntimeError):
                    self.yonk(script)

    def test_astgraph_matches_ids_then_files(self):
        report = {"collected": ["t/a.py::x", "t/a.py::y"], "selected": ["t/a.py::x"], "astgraph": {"fallback": False, "reason": None, "files": ["t/a.py"]}}
        with mock.patch.object(mutants, "pytest_run", return_value={"status": "ok", "report": report}):
            s = mutants.select_astgraph(None)
        got = {u: s.covers(u) for u in ["t/a.py::x", "t/a.py::y", "t/a.py", "t/a.py::renamed", "t/b.py"]}
        self.assertEqual(got, {"t/a.py::x": True, "t/a.py::y": False, "t/a.py": True, "t/a.py::renamed": True, "t/b.py": False})


class Report(unittest.TestCase):
    """The committed JSON and `mutants.md` agree."""

    def setUp(self):
        self.result = json.loads((HERE / "mutants-py.json").read_text())
        self.md = (HERE / "mutants.md").read_text()

    def test_table_is_rebuilt_from_the_json(self):
        block = self.md.split(mutants.BEGIN)[1].split(mutants.END)[0].strip()
        self.assertEqual(block, mutants.table(self.result).strip())

    def test_all_five_repos_have_a_row(self):
        text = mutants.table(self.result)
        for name in ("boltons", "rich", "starlette", "click", "werkzeug"):
            self.assertRegex(text, rf"(?m)^\| {name} ")
        self.assertNotIn("not run", text)  # the placeholder for a missing entry

    def test_every_miss_has_a_cause(self):
        causes = self.md.split("## Every miss and its cause")[1]
        for r in self.result["repos"]:
            for b in r.get("bugs", []):
                if any(t["missed"] for t in b["tools"].values()):
                    self.assertIn(f"`{b['id']}`", causes)


if __name__ == "__main__":
    unittest.main()
