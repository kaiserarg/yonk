"""Offline tests for report.py and collect.py.

Run: python3 -m unittest discover -s bench/landing/public
"""

import contextlib
import copy
import io
import json
import re
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]

import collect  # noqa: E402
import measure  # noqa: E402
import report  # noqa: E402

HISTORY = json.loads((HERE.parent / "fixtures" / "history.json").read_text())
CONFIG = """since = 2026-01-01
until = 2026-01-11
job_sample = 200
[[repo]]
name = "z/first"
lang = "Go"
workflow = "ci.yml"
why = "busy"
[[repo]]
name = "a/second"
lang = "Python"
workflow = "ci.yml"
why = "also busy"
"""


def history(repo: str, prs: int = 20, **change) -> dict:
    """The parent's fixture as another repo, with its pull requests repeated up to `prs`."""
    d = copy.deepcopy(HISTORY)
    for r in d["runs"]:
        r["repo"] = repo if r["repo"] == "o/r" else r["repo"]
    d["prs"] = [{**d["prs"][i % 10], "number": i + 1} for i in range(prs)]
    return {**d, "repo": repo, **change}


def quiet(f, *args):
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = f(*args)
    return code, err.getvalue()


def cells(text: str, repo: str) -> list[list[str]]:
    return [[c.strip() for c in line.strip("|").split("|")] for line in text.splitlines()
            if line.startswith(f"| {repo} |")]


class Folder(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.root)
        (self.root / "repos.toml").write_text(CONFIG)
        (self.root / "README.md").write_text(f"before\n{report.START}\nold\n{report.END}\nafter\n")

    def save(self, d: dict, name: str | None = None):
        path = report.data_path(self.root, name or d["repo"])
        path.parent.mkdir(exist_ok=True)
        path.write_text(json.dumps(d))

    def readme(self) -> str:
        return (self.root / "README.md").read_text()


class Report(Folder):
    def test_readme_is_made_from_the_saved_files(self):
        self.save(history("z/first"))
        self.save(history("a/second"))
        self.assertEqual(quiet(report.main, [], self.root), (0, ""))
        text = self.readme()
        self.assertTrue(text.startswith("before\n") and text.endswith("\nafter\n"))
        self.assertNotIn("old", text)
        pick, row = cells(text, "z/first")
        self.assertEqual(pick, ["z/first", "Go", "`ci.yml`", "busy", "1"])
        # Worked out by hand in ../test_measure.py.
        self.assertEqual(row, ["z/first", "10.0", "20", "13", "4 (30.8%)", "30m 00s", "1h 00m", "1", "4 (30.8%)",
                               "55m 00s", "1h 30m"])
        self.assertIn("2 of the 2 repos had merge queue runs", text)
        self.assertLess(text.index("| z/first"), text.index("| a/second"))  # repos.toml order, not sorted
        self.assertEqual(cells(text, "kaiserarg/yonk")[0][1:5], ["9.0", "260", "266", "1 (0.4%)"])
        self.assertIn("sample of 1000 runs, not 200", text)

    def test_check(self):
        self.save(history("z/first"))
        self.save(history("a/second"))
        self.assertEqual(quiet(report.main, ["--check"], self.root)[0], 1)
        quiet(report.main, [], self.root)
        self.assertEqual(quiet(report.main, ["--check"], self.root)[0], 0)
        edited = self.readme().replace("30.8%", "3.8%")
        (self.root / "README.md").write_text(edited)
        self.assertEqual(quiet(report.main, ["--check"], self.root)[0], 1)
        self.assertEqual(self.readme(), edited)  # --check never writes

    def test_twenty_prs_or_marked(self):
        for prs, few in ((0, True), (19, True), (20, False)):
            row = report.numbers(measure.compute(history("z/first", prs)))
            self.assertEqual(len(row), len(report.HEAD))
            self.assertEqual(row[2], str(prs))
            self.assertEqual(report.TOO_FEW in row, few)
            self.assertEqual(any("%" in c for c in row), not few)

    def test_no_main_runs_is_not_zero(self):
        row = report.numbers(measure.compute(history("z/first", runs=[], jobs={}, sample=[], attempts={})))
        self.assertEqual(row[3:9], ["0"] + ["n/a"] * 5)

    def test_says_when_no_queue_was_seen(self):
        for name in ("z/first", "a/second"):
            d = history(name)
            d["runs"] = [r for r in d["runs"] if r["event"] != "merge_group"]
            self.save(d)
        quiet(report.main, [], self.root)
        self.assertIn("No repo had a merge queue run", self.readme())

    def test_wrong_or_missing_files_are_errors(self):
        self.save(history("z/first"))
        before = self.readme()
        cases = [(None, "no saved history for a/second"),
                 (history("x/y"), "repo is 'x/y'"),
                 (history("a/second", since="2026-01-02T00:00:00Z"), "since is"),
                 (history("a/second", until="2026-01-10T00:00:00Z"), "until is"),
                 (history("a/second", workflows=[".github/workflows/lint.yml"]), "workflows is"),
                 (history("a/second", schema=99), "is not a history")]
        for data, message in cases:
            if data:
                self.save(data, "a/second")
            for argv in ([], ["--check"]):
                code, err = quiet(report.main, argv, self.root)
                self.assertEqual(code, 1)
                self.assertIn(message, err)
        self.assertEqual(self.readme(), before)


class Collect(Folder):
    def test_arguments(self):
        with mock.patch.object(measure, "main", return_value=0) as m:
            self.assertEqual(quiet(collect.collect, self.root)[0], 0)
        self.assertEqual([c.args[0][1] for c in m.call_args_list], ["z/first", "a/second"])
        self.assertEqual(m.call_args_list[0].args[0], [
            "--repo", "z/first", "--since", "2026-01-01", "--until", "2026-01-11", "--workflow", "ci.yml",
            "--job-sample", "200", "--out", str(self.root / "data" / "z-first.json")])

    def test_skips_a_saved_repo(self):
        self.save(history("z/first"))
        with mock.patch.object(measure, "main", return_value=0) as m:
            self.assertEqual(quiet(collect.collect, self.root)[0], 0)
        self.assertEqual([c.args[0][1] for c in m.call_args_list], ["a/second"])

    def test_carries_on_after_a_failure(self):
        for first in (1, KeyError("jobs")):
            with mock.patch.object(measure, "main", side_effect=[first, 0]) as m:
                code, err = quiet(collect.collect, self.root)
            self.assertEqual((code, m.call_count), (1, 2))
            self.assertIn("not saved: z/first\n", err)


class Committed(unittest.TestCase):
    """The real repos.toml, data/ and README.md."""

    cfg = report.read_config(HERE)

    def test_config(self):
        repos = self.cfg["repo"]
        self.assertEqual(len({r["name"] for r in repos}), 10)
        self.assertEqual(len(repos), 10)
        self.assertEqual({r["lang"] for r in repos}, {"TypeScript", "Python", "Go"})
        self.assertTrue(all(r["why"].strip() and r["workflow"] for r in repos))
        self.assertEqual((self.cfg["until"] - self.cfg["since"]).days, 14)
        self.assertEqual(self.cfg["job_sample"], 200)

    def test_readme_matches_the_saved_files(self):
        if any((HERE / "data").glob("*.json")):
            self.assertEqual(quiet(report.main, ["--check"]), (0, ""))
            return
        # Until collect.py has run, the README must say so and show no numbers.
        tables = (HERE / "README.md").read_text().split(report.START)[1].split(report.END)[0]
        self.assertIn("**Not measured yet.**", tables)
        self.assertIsNone(re.search(r"\d|\|", tables))

    def test_every_repo_has_twenty_prs_or_is_marked(self):
        if not any((HERE / "data").glob("*.json")):
            self.skipTest("no history saved yet: run collect.py")
        for d in report.load(HERE, self.cfg):
            row = report.numbers(measure.compute(d))
            self.assertTrue(int(row[2]) >= 20 or report.TOO_FEW in row, d["repo"])


if __name__ == "__main__":
    unittest.main()
