"""Offline tests for bench/verify/mutants.py:
`python3 -m unittest discover -s bench/verify`.

The end-to-end tests build a small git repo and run the benchmark on it with
stub selectors (no network, no yonk). They need pytest and are skipped
without it."""

import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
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


# ---------------------------------------------------------------------------
# TypeScript mode. A stub stands in for Vitest; the sites need Node and
# TypeScript, and those tests are skipped without them.


def find_typescript() -> str | None:
    found = os.environ.get("MUTANTS_TYPESCRIPT")
    if not found and shutil.which("npm") and shutil.which("node"):
        root = subprocess.run(["npm", "root", "-g"], capture_output=True, text=True).stdout.strip()
        found = str(Path(root) / "typescript")
    return found if found and (Path(found) / "package.json").is_file() else None


TYPESCRIPT = find_typescript()
TS_OPTS = {"seed": 0, "bugs": 2, "max_tries": 50}

# A test is a comment, `// test NAME: FILE has TEXT`, and passes while it holds.
# `--changed` lists only the tests in the changed file's own package.
STUB_VITEST = r"""#!/usr/bin/env python3
import glob, json, os, re, subprocess, sys
args = sys.argv[1:]
value = lambda flag: next((a.split("=", 1)[1] for a in args if a.startswith(flag + "=")), None)
files = sorted(glob.glob("packages/*/test/*.test.ts"))
if args[0] == "--version":
    print("vitest/0-stub")
elif args[0] == "list":
    changed = subprocess.run(["git", "diff", "--name-only", "HEAD"], capture_output=True, text=True).stdout.split()
    kept = [f for f in files if any(c.split("/")[1] == f.split("/")[1] for c in changed)]
    json.dump([{"file": os.path.abspath(f)} for f in kept], open(value("--json"), "w"))
else:
    keep = [a for a in args[1:] if not a.startswith("-")]
    results, failed = [], False
    for f in files:
        if keep and f not in keep:
            continue
        tests = []
        for name, path, text in re.findall(r"// test (.+?): (\S+) has (.+)", open(f).read()):
            ok = text in open(path).read()
            failed |= not ok
            tests.append({"fullName": name, "status": "passed" if ok else "failed", "duration": 100})
        bad = any(t["status"] == "failed" for t in tests)
        results.append({"name": os.path.abspath(f), "status": "failed" if bad else "passed", "assertionResults": tests})
    json.dump({"testResults": results}, open(value("--outputFile"), "w"))
    sys.exit(failed)
"""


def vitest_report(root: Path, **files) -> dict:
    return {"testResults": [{"name": str(root / f), "status": status, "assertionResults": [
        {"fullName": n, "status": s, "duration": 500} for n, s in tests]} for f, (status, tests) in files.items()]}


@unittest.skipUnless(TYPESCRIPT, "needs Node and TypeScript (MUTANTS_TYPESCRIPT)")
class TsSites(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.tools = mutants.ts_tools(self.tmp / "work", TYPESCRIPT)

    def bugs(self, sources: list[str], ext="ts") -> list[list[tuple[str, str]]]:
        """Per source: each bug's kind and the source with it in."""
        names = [f"f{i}.{ext}" for i in range(len(sources))]
        for name, src in zip(names, sources):
            (self.tmp / name).write_bytes(src.encode())
        found = self.tools.ask("sites", self.tmp, names)
        sites = [{"file": n, **s} for n in names for s in found[n]["sites"]]
        for s, ok in zip(sites, self.tools.ask("check", self.tmp, sites)):
            s["invalid"] = not ok
        clone = mutants.TsClone({"name": "x"}, self.tmp, "yonk", self.tools)
        return [[(s["kind"], (clone.apply(src.encode(), s) or b"INVALID").decode()) for s in sites if s["file"] == n]
                for n, src in zip(names, sources)]

    def test_each_kind(self):
        cases = [
            ("a === b;", "compare", "a !== b;"),
            ("a !== b;", "compare", "a === b;"),
            ("a == b;", "compare", "a != b;"),
            ("a != b;", "compare", "a == b;"),
            ("a < b;", "compare", "a >= b;"),
            ("a >= b;", "compare", "a < b;"),
            ("a > b;", "compare", "a <= b;"),
            ("a <= b;", "compare", "a > b;"),
            ("a + b;", "arithmetic", "a - b;"),
            ("a - b;", "arithmetic", "a + b;"),
            ("a += 1;", "arithmetic", "a -= 1;"),
            ("a -= 1;", "arithmetic", "a += 1;"),
            ("if (a) {}", "condition", "if (!(a)) {}"),
            ("while (a && b) {}", "condition", "while (!(a && b)) {}"),
            ("x = a ? 1 : 2;", "condition", "x = !(a) ? 1 : 2;"),
            ("if (a instanceof B) {}", "condition", "if (!(a instanceof B)) {}"),
            ("function f() { return true }", "constant", "function f() { return false }"),
            ("function f() { return false }", "constant", "function f() { return true }"),
            ("function f() { return 1 }", "constant", "function f() { return 2 }"),
            ("function f() { return 'a' }", "constant", 'function f() { return "" }'),
            ("function f() { return `a` }", "constant", 'function f() { return "" }'),
            ("function f() { return '' }", "constant", 'function f() { return "x" }'),
            # Comments between the operands, and offsets after text of 2, 3 and
            # 4 UTF-8 bytes a character (the last is two UTF-16 units).
            ("a /* !== */ === b;", "compare", "a /* !== */ !== b;"),
            ("x = 'é→😀' === b;", "compare", "x = 'é→😀' !== b;"),
            ("\ufeffa === b;", "compare", "\ufeffa !== b;"),
            # An edit that isn't valid code is never tried.
            ("a+-b;", "arithmetic", "INVALID"),
        ]
        for (src, kind, want), got in zip(cases, self.bugs([c[0] for c in cases])):
            with self.subTest(src):
                self.assertEqual(got, [(kind, want)])

    def test_passed_over(self):
        sources = [
            "a * b;",
            "a && b;",
            "function f() { return null }",
            "function f() { return x }",
            "type T<A> = A extends string ? 1 : 2;",
            "const f = (x: Array<number>): x is any => g<string>(x);",
            "if (import.meta.vitest) { x = a + b }",
        ]
        self.assertEqual(self.bugs(sources), [[]] * len(sources))

    def test_a_lone_comparison_is_one_bug(self):
        for got in self.bugs(["if (a === b) {}", "while ((a < b)) {}", "x = a > b ? 1 : 2;"]):
            self.assertEqual([k for k, _ in got], ["compare"])

    def test_jsx(self):
        self.assertEqual(self.bugs(["x = <A b={c === d} />;"], "tsx"), [[("compare", "x = <A b={c !== d} />;")]])

    def test_which_files_and_which_packages_are_imported(self):
        code = "export const f = (a, b) => a + b;\n"
        root = git_repo(self.tmp / "repo", {
            "packages/a/package.json": '{"name": "@x/a"}',
            "packages/a/src/index.ts": code,
            "packages/a/src/index.test.ts": "import '@x/c';\n" + code,
            "packages/a/src/types.d.ts": code,
            "packages/b/package.json": '{"name": "@x/b"}',
            "packages/b/src/index.ts": "import { f } from '@x/a/sub';\nimport '@x/b';\n" + code,
            "packages/c/package.json": '{"name": "@x/c"}',  # only a test imports it
            "packages/c/src/index.ts": code,
            "packages/d/package.json": '{"name": "@x/d"}',
            "packages/d/src/index.ts": code,
        })
        cfg = {"name": "x", "code": ["packages/*/src/*"], "exclude": ["packages/d/*"]}
        first, count = mutants.ordered_ts_sites(root, cfg, 0, self.tools, 2)
        self.assertEqual((len(first), count), (2, 3))
        sites, _ = mutants.ordered_ts_sites(root, cfg, 0, self.tools, 50)
        self.assertEqual({(s["package"], s["shared"]) for s in sites}, {("@x/a", True), ("@x/b", False), ("@x/c", False)})
        self.assertEqual(sites[:2], first)
        self.assertEqual(sites, mutants.ordered_ts_sites(root, cfg, 0, self.tools, 50)[0])
        self.assertTrue(any(sites != mutants.ordered_ts_sites(root, cfg, n, self.tools, 50)[0] for n in range(1, 6)))


class TsLocal(unittest.TestCase):
    """A workspace where `lib` is imported by `app`, with a stub Vitest."""

    FILES = {
        ".gitignore": "ignored/\n",
        "package.json": '{"packageManager": "pnpm@0"}',
        "node_modules/.bin/vitest": STUB_VITEST,
        "packages/lib/package.json": '{"name": "@x/lib"}',
        "packages/lib/src/add.ts": "export const add = (a, b) => a + b;\n",
        "packages/lib/src/same.ts": "export const same = (a, b) => a === b;\n",
        "packages/lib/test/add.test.ts": "// test adds: packages/lib/src/add.ts has a + b\n// test runs: packages/lib/src/add.ts has add\n",
        "packages/app/package.json": '{"name": "@x/app"}',
        "packages/app/src/one.ts": "import '@x/lib';\nexport const one = (a, b) => a < b;\n",
        "packages/app/src/two.ts": "export const two = (a, b) => a > b;\n",
        "packages/app/src/three.ts": "export const three = (a, b) => a - b;\n",
        "packages/app/test/app.test.ts": "// test sums: packages/lib/src/add.ts has a + b\n// test same: packages/lib/src/same.ts has ===\n"
        "// test one: packages/app/src/one.ts has a < b\n// test two: packages/app/src/two.ts has a > b\n// test three: packages/app/src/three.ts has a - b\n",
    }

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.tools = mutants.ts_tools(self.tmp / "tools", TYPESCRIPT or "")

    def cfg(self, extra: dict | None = None) -> dict:
        root = self.tmp / "origin"
        stub = root / "node_modules/.bin/vitest"
        stub.parent.mkdir(parents=True)
        stub.touch(0o755)
        return {"name": "demo", "path": str(git_repo(root, {**self.FILES, **(extra or {})})), "code": ["packages/*/src/*"]}

    def clone(self, stub: str | None = None) -> mutants.TsClone:
        c = mutants.TsClone(self.cfg({"node_modules/.bin/vitest": stub} if stub else None), self.tmp / "work", "yonk", self.tools)
        c.prepare()
        return c


@unittest.skipUnless(TYPESCRIPT, "needs Node and TypeScript (MUTANTS_TYPESCRIPT)")
class TsEndToEnd(TsLocal):
    def run_repo(self, bugs):
        return mutants.run_repo(self.cfg(), {**TS_OPTS, "bugs": bugs}, {
            "yonk": only_files("packages/app/test/app.test.ts"),
            "vitest": mutants.select_vitest_changed,
        }, self.tmp / "work", "yonk", workers=2, tools=self.tools)

    def test_caught_missed_and_skipped_files(self):
        # Two bugs in lib (imported by app), and one of app's three.
        r = self.run_repo(3)
        self.assertNotIn("error", r)
        self.assertEqual((r["clean"]["tests"], r["clean"]["files"], r["versions"]["package_manager"]), (7, 2, "pnpm@0"))
        self.assertEqual(sorted((b["package"], b["shared"]) for b in r["bugs"]), [("@x/app", False), ("@x/lib", True), ("@x/lib", True)])
        by_file = {b["file"]: b for b in r["bugs"]}
        add = by_file["packages/lib/src/add.ts"]
        self.assertEqual((add["before"], add["after"]), ("export const add = (a, b) => a + b;", "export const add = (a, b) => a - b;"))
        self.assertEqual(add["failing"], 2)
        self.assertEqual(add["tools"]["yonk"]["missed"], ["packages/lib/test/add.test.ts::adds"])
        self.assertEqual(add["tools"]["vitest"]["missed"], ["packages/app/test/app.test.ts::sums"])
        self.assertEqual(add["fails_alone"], {"packages/lib/test/add.test.ts::adds": True, "packages/app/test/app.test.ts::sums": True})
        self.assertEqual([t["skipped_files"] for t in add["tools"].values()], [1, 1])

        out = self.tmp / "out.json"
        mutants.save(out, {"lang": "ts", "expected": ["demo", "gone"], "repos": [r]})
        text = subprocess.run([sys.executable, "-I", str(HERE / "mutants.py"), "--render", str(out)], capture_output=True, text=True, check=True).stdout
        self.assertIn(f"| demo (`{r['head'][:10]}`) | 1 | 50.0% | 3 | 2 | 50.0% | 2 | 4 | 3 (2) |", text)
        self.assertIn("| gone | none: not run |", text)
        self.assertNotIn("Total", text)

    def test_at_least_half_of_the_bugs_are_shared(self):
        # Five sites, two of them in lib: app's third is passed over.
        r = self.run_repo(5)
        self.assertEqual([b["shared"] for b in r["bugs"]].count(True), 2)
        self.assertEqual((len(r["bugs"]), r["passed_over"], r["tried"]), (4, 1, 4))


class TsRunner(TsLocal):
    def test_report(self):
        root = self.tmp
        report = vitest_report(root, **{
            "a.test.ts": ("failed", [("x", "passed"), ("x", "failed"), ("y", "passed"), ("later", "todo"), ("off", "skipped")]),
            "broken.test.ts": ("failed", []),
            "hook.test.ts": ("failed", [("z", "skipped")]),
            "good.test.ts": ("passed", [("x", "passed")]),
        })
        report["testResults"] += vitest_report(root, **{"good.test.ts": ("failed", [("x", "failed")])})["testResults"]  # a second project
        r = mutants.read_vitest(report, root)
        self.assertEqual(r["files"], ["a.test.ts", "broken.test.ts", "good.test.ts", "hook.test.ts"])
        self.assertEqual(mutants.failing_units(r), ["a.test.ts::x", "broken.test.ts", "good.test.ts::x", "hook.test.ts"])
        self.assertEqual(r["seconds"], {"a.test.ts::x": 1.0, "a.test.ts::y": 0.5, "good.test.ts::x": 1.0})

    def test_runs_that_cannot_be_used(self):
        head = "#!/usr/bin/env python3\nimport json, sys, time\nout = next(a[13:] for a in sys.argv if a.startswith('--outputFile='))\n"
        empty = head + "json.dump({'testResults': []}, open(out, 'w'))\n"
        for i, (stub, expected, want) in enumerate([
            (head, set(), "no report from Vitest"),
            (head + "open(out, 'w').write('{')\n", set(), "no report from Vitest"),
            (empty, {"a.test.ts"}, "a test file is missing from the report"),
            (empty + "sys.exit(1)\n", set(), "Vitest exit 1 without a failing test"),
            (head + "time.sleep(60)\n", set(), "timeout"),
        ]):
            with self.subTest(want), tempfile.TemporaryDirectory() as t:
                self.tmp = Path(t)
                c = self.clone(stub)
                c.test_files = expected
                r = c.suite(timeout=1 if want == "timeout" else 30)
                self.assertEqual((r["status"], r["report"]), (want, None))

    def test_environment(self):
        with mock.patch.dict(os.environ, {"NODE_OPTIONS": "--no-warnings"}):
            env = self.clone().env()
        self.assertEqual(env["NODE_OPTIONS"], f"--no-warnings {mutants.NODE_HEAP}")
        self.assertEqual(env["CI"], "true")  # or a missing snapshot is written

    def test_vitest_changed(self):
        c = self.clone()
        c.test_files = {"packages/app/test/app.test.ts", "packages/lib/test/add.test.ts"}
        mutants.check_vitest_changed(c)
        site = {"file": "packages/lib/src/add.ts", "start": 0, "end": 0, "new": "// bug\n"}
        self.assertTrue(c.seed(site))
        c.before_selector(site)
        s = mutants.select_vitest_changed(c)
        self.assertEqual((s.mode, s.covers("packages/lib/test/add.test.ts::adds"), s.covers("packages/app/test/app.test.ts")), ("selected", True, False))

    def test_vitest_changed_with_bad_output_raises(self):
        head = "#!/usr/bin/env python3\nimport json, os, sys\nout = next(a[7:] for a in sys.argv if a.startswith('--json='))\n"
        for body in ["", "open(out, 'w').write('nonsense')\n", "json.dump([{}], open(out, 'w'))\n", "json.dump([], open(out, 'w')); sys.exit(1)\n"]:
            with self.subTest(body), tempfile.TemporaryDirectory() as t:
                self.tmp = Path(t)
                with self.assertRaisesRegex(RuntimeError, "vitest list --changed"):
                    mutants.select_vitest_changed(self.clone(head + body))

    def test_vitest_that_ignores_changed_raises(self):
        c = self.clone("#!/usr/bin/env python3\nimport json, os, sys\nout = next(a[7:] for a in sys.argv if a.startswith('--json='))\n"
                       "json.dump([{'file': os.path.abspath('a.test.ts')}], open(out, 'w'))\n")
        with self.assertRaisesRegex(RuntimeError, "on the clean tree"):
            mutants.check_vitest_changed(c)

    def test_a_tree_with_more_than_the_bug_raises(self):
        site = {"file": "packages/lib/src/add.ts", "start": 0, "end": 0, "new": "// bug\n"}
        c = self.clone()
        c.seed(site)
        (c.clone / "pnpm-lock.yaml").write_text("x")
        with self.assertRaisesRegex(RuntimeError, "more than the bug"):
            c.before_selector(site)
        c.seed(site)  # which cleans up
        c.before_selector(site)


class Missing(unittest.TestCase):
    """`--missing` records a reason and nothing else."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.config, self.out = Path(tmp.name) / "c.toml", Path(tmp.name) / "out.json"
        self.config.write_text('lang = "ts"\nseed = 3\nbugs = 4\nmax_tries = 5\n' + "".join(
            f'[[repo]]\nname = "{n}"\nurl = "https://x/{n}"\nhead = "{n}1"\n' for n in ("one", "two", "three")))
        tool = {"missed": [], "skipped_files": 1}
        self.done = [
            {"name": n, "head": f"{n}1", "clean": {"files": 2}, "bugs": [{"failing": 1, "shared": True, "tools": {"yonk": tool, "vitest": tool}}]}
            for n in ("one", "three")
        ]
        mutants.save(self.out, {"lang": "ts", "expected": ["one", "two", "three"], "repos": self.done})

    def missing(self, value: str) -> int:
        # A build or an install would go through `run.sh`.
        with mock.patch.object(mutants.run, "sh", side_effect=AssertionError("ran a command")), \
                mock.patch.object(mutants, "run_repo", side_effect=AssertionError("ran a repo")):
            return mutants.main(["--config", str(self.config), "--out", str(self.out), "--missing", value])

    def test_the_reason_is_shown_and_the_other_repos_are_kept(self):
        self.assertEqual(self.missing("two=too slow: a=b | c\n  d"), 0)
        result = mutants.load(self.out)
        self.assertEqual([r["name"] for r in result["repos"]], ["one", "two", "three"])
        self.assertEqual([result["repos"][0], result["repos"][2]], self.done)
        self.assertEqual(result["repos"][1], {"name": "two", "url": "https://x/two", "head": "two1", "seed": 3, "wanted": 4, "error": "too slow: a=b | c\n  d"})
        lines = mutants.table(result).splitlines()
        self.assertEqual(len(lines), 5)
        self.assertTrue(lines[3].startswith("| two | none: too slow: a=b \\| c d |"), lines[3])
        self.assertEqual(len({line.replace("\\|", "").count("|") for line in lines}), 1)

        self.assertEqual(self.missing("two=another reason"), 0)  # a reason may be replaced
        self.assertEqual([r.get("error") for r in mutants.load(self.out)["repos"]], [None, "another reason", None])
        self.assertFalse(mutants.finished(mutants.load(self.out)["repos"][1], {"head": "two1"}, {"seed": 3, "bugs": 4}))

    def test_refusals_change_nothing(self):
        before = self.out.read_bytes()
        for value, message in [
            ("four=slow", "no repo 'four'"),
            ("two", "give a reason"),
            ("two= ", "give a reason"),
            ("one=slow", "one has a result"),
        ]:
            with self.subTest(value), mock.patch("sys.stderr", new_callable=io.StringIO) as err:
                with self.assertRaises(SystemExit) as stop:
                    self.missing(value)
                self.assertEqual(stop.exception.code, 2)
                self.assertIn(message, err.getvalue())
                self.assertEqual(self.out.read_bytes(), before)


class TsReport(unittest.TestCase):
    """The committed JSON and `mutants-ts.md` agree."""

    def setUp(self):
        self.result = json.loads((HERE / "mutants-ts.json").read_text())
        self.md = (HERE / "mutants-ts.md").read_text()
        self.table = mutants.table(self.result)
        self.names = [r["name"] for r in tomllib.loads((HERE / "mutants-ts.toml").read_text())["repo"]]

    def test_table_is_rebuilt_from_the_json(self):
        text = subprocess.run([sys.executable, "-I", str(HERE / "mutants.py"), "--render", str(HERE / "mutants-ts.json")], capture_output=True, text=True, check=True).stdout
        block = self.md.split(mutants.BEGIN)[1].split(mutants.END)[0].strip()
        self.assertEqual(block, text.strip())

    def test_missed_then_skipped_per_repo_with_no_total(self):
        lines = self.table.splitlines()
        header = [c.strip() for c in lines[0].strip("|").split("|")]
        self.assertEqual(header[1:3], ["Yonk: missed", "test files skipped"])
        self.assertEqual(len(lines) - 2, len(self.names))
        self.assertNotIn("total", self.table.lower())

    def test_every_repo_has_a_row_or_a_reason(self):
        self.assertEqual(len(self.names), 3)
        self.assertNotIn("not run", self.table)  # the placeholder for a missing entry
        for name in self.names:
            self.assertRegex(self.table, rf"(?m)^\| {name} (\(`|\| none: \S)")

    def test_at_least_half_of_the_bugs_are_in_imported_packages(self):
        for r in self.result["repos"]:
            bugs = r.get("bugs", [])
            self.assertGreaterEqual(2 * sum(b["shared"] for b in bugs), len(bugs), r["name"])

    def test_every_miss_has_a_cause(self):
        causes = self.md.split("## Every miss and its cause")[1]
        for r in self.result["repos"]:
            for b in r.get("bugs", []):
                if any(t["missed"] for t in b["tools"].values()):
                    self.assertIn(f"`{b['id']}`", causes)


if __name__ == "__main__":
    unittest.main()
