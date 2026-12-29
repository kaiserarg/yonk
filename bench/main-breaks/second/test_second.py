"""Tests for bench/main-breaks/second. No network:

    python3 -m unittest discover -s bench/main-breaks/second

The saved data must pass every test the first sample's data passes, so those tests
run here unchanged on this directory. The code they share is tested in ../.
"""

import contextlib
import importlib.util
import io
import os
import re
import sys
import tempfile
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
FIRST = os.path.dirname(HERE)


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


collect = load("mb2_wrap_collect", os.path.join(HERE, "collect.py")).wrap()
report = load("mb2_wrap_report", os.path.join(HERE, "report.py"))


def first_tests():
    """A fresh copy of the first sample's tests, pointed at this directory."""
    mod = load("mb2_first_tests", os.path.join(FIRST, "test_main_breaks.py"))
    mod.HERE, mod.collect = HERE, collect
    mod.report.load.__defaults__ = (HERE,)
    mod.report.main.__defaults__ = (HERE,)
    return mod


# In a namespace of its own: unittest would run the first sample's classes again
# if they were names of this module.
base = first_tests()


def spec_sections(readme):
    """The text under each `### ` heading, up to the next `## ` or `### `."""
    parts = re.split(r"^(##|###) (.+)\n", readme, flags=re.M)
    return {h: text for level, h, text in zip(parts[1::3], parts[2::3], parts[3::3])
            if level == "###"}


def config(root):
    with open(os.path.join(root, "repos.toml"), "rb") as f:
        return tomllib.load(f)


class SecondSavedData(base.SavedData):
    """Criterion 1: the same tables, made from saved data, with each break linked."""

    def test_every_catchable_miss_has_a_bead(self):
        """Replaces the first sample's test, which wants a bead id for every miss.

        An id exists only after the bead is filed, and that happens after this change
        lands. Until then each miss must name the README section that is the bead's spec.
        """
        with open(os.path.join(HERE, "README.md"), encoding="utf-8") as f:
            specs = spec_sections(f.read())
        used = set()
        for v, o in base.report.outcomes_of(self.d, base.report.kept(self.d)):
            note = self.d["outcomes"][v["sha"]]
            if o != "missed" or not note["catchable"]:
                continue
            with self.subTest(v["sha"]):
                kind = note.get("kind")
                self.assertIn(kind, specs, "kind must be the heading of a README section")
                used.add(kind)
                self.assertIn("**Say:**", specs[kind])
                self.assertIn("**Do not flag:**", specs[kind])
                for side in ("first", "second"):
                    self.assertIn(f"(https://github.com/{v['repo']}/commit/{v[side]})", specs[kind])
                if "bead" in note:
                    self.assertRegex(note["bead"], r"^yonk-")
        self.assertEqual({k for k, text in specs.items() if "**Say:**" in text}, used)


class SecondSample(unittest.TestCase):
    def setUp(self):
        self.cfg, self.first = config(HERE), config(FIRST)
        with open(os.path.join(HERE, "README.md"), encoding="utf-8") as f:
            self.readme = f.read()

    def test_the_wrapped_collector_reads_and_writes_here(self):
        self.assertEqual(collect.CONFIG, os.path.join(HERE, "repos.toml"))
        self.assertEqual(collect.DATA, os.path.join(HERE, "data"))
        self.assertEqual(collect.load_config(), self.cfg)
        self.assertEqual(collect.config_hash(), collect.config_hash(os.path.join(HERE, "repos.toml")))
        self.assertNotEqual(collect.config_hash(), collect.config_hash(os.path.join(FIRST, "repos.toml")))

    def test_the_rules_are_those_of_the_first_sample(self):
        for table, own in (("rules", {"seed"}), ("stop", {"max_rounds"}), ("groups", set())):
            a, b = self.first[table], self.cfg[table]
            self.assertEqual(set(a), set(b))
            self.assertEqual({k for k in a if a[k] != b[k]}, own, table)

    def test_ten_new_repos_half_with_many_agent_changes_in_all_languages(self):
        names = {r["name"] for r in self.cfg["repo"]}
        self.assertEqual(len(names), 10)
        self.assertFalse(names & {r["name"] for r in self.first["repo"]})
        self.assertEqual(sum(r.get("agent_heavy", False) for r in self.cfg["repo"]), 5)
        self.assertEqual({r["lang"] for r in self.cfg["repo"]}, {"ts", "python", "go"})
        for r in self.cfg["repo"]:
            self.assertRegex(r["head"], r"^[0-9a-f]{40}$")
            self.assertTrue(r["licence"])

    def test_the_readme_names_the_yonk_that_was_run(self):
        yonk = {r["checks"]["yonk"] for r in base.report.load()["repos"].values()}
        self.assertEqual(len(yonk), 1)
        self.assertIn(yonk.pop(), self.readme)
        self.assertRegex(self.readme, r"yonk \d+\.\d+\.\d+")

    def test_every_break_also_counted_in_the_wider_number_is_a_real_pair(self):
        d = base.report.load()
        for v in base.report.kept(d) + base.report.wider(d):
            checks = {b["candidate"]: b for b in d["repos"][v["repo"]]["checks"]["breaks"]}
            with self.subTest(v["sha"]):
                self.assertEqual(checks[v["sha"]]["merge"], v["second"])

    def test_check_fails_on_a_stale_readme_and_names_it(self):
        with tempfile.TemporaryDirectory() as t:
            for name in ("data", "repos.toml"):
                os.symlink(os.path.join(HERE, name), os.path.join(t, name))
            with open(os.path.join(t, "README.md"), "w", encoding="utf-8") as f:
                f.write(re.sub(r"\| \*\*All\*\* \|", "| **Everything** |", self.readme, count=1))
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                self.assertEqual(report.main(["--check"], t), 1)
            self.assertIn("bench/main-breaks/second/README.md", err.getvalue())
            self.assertEqual(report.main([], t), 0)
            self.assertEqual(report.main(["--check"], t), 0)


if __name__ == "__main__":
    unittest.main()
