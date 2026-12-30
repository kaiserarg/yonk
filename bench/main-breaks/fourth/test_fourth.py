"""Tests for bench/main-breaks/fourth. No network:

    python3 -m unittest discover -s bench/main-breaks/fourth

The saved data must pass every test the second sample's data passes, so those tests
run here on this directory. Only what differs between the samples is replaced.
"""

import contextlib
import hashlib
import importlib.util
import io
import os
import re
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
MAIN = os.path.dirname(HERE)


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


collect = load("mb4_wrap_collect", os.path.join(HERE, "collect.py")).wrap()
report = load("mb4_wrap_report", os.path.join(HERE, "report.py"))


def second_tests():
    """A fresh copy of the second sample's tests, pointed at this directory."""
    mod = load("mb4_second_tests", os.path.join(MAIN, "second", "test_second.py"))
    mod.HERE = mod.base.HERE = HERE
    mod.collect = mod.base.collect = collect
    mod.report = report
    mod.base.report.load.__defaults__ = mod.base.report.main.__defaults__ = (HERE,)
    return mod


# In a namespace of its own: unittest would run the second sample's classes again
# if they were names of this module.
second = second_tests()


def draw(cfg):
    """The repos the written rule of [choice] gives, per language in its order."""
    seed, choice = cfg["rules"]["seed"], cfg["choice"]
    got = []
    for lang, pool in choice["pool"].items():
        order = sorted((r for r in pool if r not in choice["replaced"]),
                       key=lambda r: hashlib.sha256(f"{seed}:pool:{r}".encode()).hexdigest())
        got += [(r, lang) for r in order[:choice["take"][lang]]]
    return got


class FourthSavedData(second.SecondSavedData):
    """The tables, numbers, links, stop rule and verdicts, from this directory's data."""

    def test_these_tests_read_this_sample(self):
        self.assertEqual(set(self.d["repos"]), {r["name"] for r in second.config(HERE)["repo"]})

    def test_the_readme_says_the_sample_stops_being_a_fair_test(self):
        text = " ".join(self.readme.split())
        self.assertIn("a fair test only until checks are built from its misses", text)
        self.assertIn("never added together", text)


class FourthSample(second.SecondSample):
    # Replaced below: here the rules are the second sample's, and the repos are drawn.
    test_the_rules_are_those_of_the_first_sample = None
    test_ten_new_repos_half_with_many_agent_changes_in_all_languages = None
    test_check_fails_on_a_stale_readme_and_names_it = None

    def test_the_rules_are_those_of_the_third_sample_but_for_the_merges_per_repo(self):
        before = second.config(os.path.join(MAIN, "third"))
        for table, own in (("rules", {"seed", "sample_per_repo"}), ("stop", set()), ("groups", set())):
            a, b = before[table], self.cfg[table]
            self.assertEqual(set(a), set(b))
            self.assertEqual({k for k in a if a[k] != b[k]}, own, table)
        self.assertEqual(self.cfg["rules"]["sample_per_repo"] * len(self.cfg["repo"]), 200)

    def test_twenty_new_repos_as_the_written_rule_draws_them(self):
        repos = [(r["name"], r["lang"]) for r in self.cfg["repo"]]
        self.assertEqual(len(set(repos)), 20)
        self.assertEqual(repos, draw(self.cfg))
        dirs = (MAIN, os.path.join(MAIN, "second"), os.path.join(MAIN, "third"))
        old = {r["name"] for d in dirs for r in second.config(d)["repo"]}
        self.assertEqual(len(old), 30)
        self.assertFalse(old & {r for pool in self.cfg["choice"]["pool"].values() for r in pool})
        for r in self.cfg["repo"]:
            self.assertRegex(r["head"], r"^[0-9a-f]{40}$")
            self.assertTrue(r["licence"])

    def test_a_check_may_take_5400_seconds(self):
        self.assertEqual(collect.run_check.__defaults__, (5400,))

    def test_check_fails_on_a_stale_readme_and_names_this_one(self):
        with tempfile.TemporaryDirectory() as t:
            for name in ("data", "repos.toml"):
                os.symlink(os.path.join(HERE, name), os.path.join(t, name))
            with open(os.path.join(t, "README.md"), "w", encoding="utf-8") as f:
                f.write(re.sub(r"\| \*\*All\*\* \|", "| **Everything** |", self.readme, count=1))
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                self.assertEqual(report.main(["--check"], t), 1)
            self.assertIn("bench/main-breaks/fourth/README.md", err.getvalue())
            self.assertEqual(report.main([], t), 0)
            self.assertEqual(report.main(["--check"], t), 0)


if __name__ == "__main__":
    unittest.main()
