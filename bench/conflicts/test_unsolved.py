"""UNSOLVED.md lists every conflict of the run that no tool removes, once, and
its totals add up. No network: python3 -m unittest discover -s bench/conflicts"""

import collections
import importlib.util
import os
import re
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
RUNS = os.path.join(os.path.dirname(HERE), "runs")
spec = importlib.util.spec_from_file_location("unsolved_pairs", os.path.join(RUNS, "agent_pairs_replay.py"))
bench = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bench)


def cells(line):
    return [c.strip() for c in line.strip().strip("|").split("|")]


class Unsolved(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with open(os.path.join(HERE, "UNSOLVED.md"), encoding="utf-8") as f:
            text = f.read()
        lines = [cells(x) for x in text.split("\n") if x.startswith("| ")]
        cls.files = [c for c in lines if len(c) == 6 and re.fullmatch(r"[0-9a-f]{10}", c[1])]
        cls.kinds = {c[0]: c for c in lines if len(c) == 6 and re.fullmatch(r"[A-Z]\d", c[0])}
        cls.total = next(c for c in lines if c[0] == "all")
        cls.drafts = dict(re.findall(r'<a id="bead-(\w+)"></a>\n(### .*?)(?=<a id=|\n## )', text, re.S))

    def test_lists_each_unsolved_file_once(self):
        run = bench.load_run(os.path.join(RUNS, "20261224T133608Z-agent-prs-all"))
        want = {(x["repo"], merge[:10], f"`{path}`") for (merge, path), x in run.items()
                if x["git"] and x["left"] == set(bench.TOOLS)}
        self.assertEqual(len(want), 188)
        self.assertEqual(len(self.files), 188)
        self.assertEqual({tuple(c[:3]) for c in self.files}, want)

    def test_totals_add_up(self):
        count = collections.Counter(c[3] for c in self.files)
        self.assertEqual({k: int(c[2]) for k, c in self.kinds.items()}, dict(count))
        for col in (2, 3):
            self.assertEqual(sum(int(c[col]) for c in self.kinds.values()), int(self.total[col]))

    def test_each_file_has_the_verdict_of_its_kind(self):
        for c in self.files:
            self.assertEqual(c[4], self.kinds[c[3]][4], c)

    def test_each_kind_with_one_answer_and_3_files_has_a_bead(self):
        want = {k.lower() for k, c in self.kinds.items() if c[4] == "one answer"}
        self.assertEqual(set(self.drafts), want)
        for k, text in self.drafts.items():
            self.assertGreaterEqual(int(self.kinds[k.upper()][2]), 3, k)
            for part in ("**Files:**", "**Rule:**", "**Must stay a conflict:**", "**Touches:**"):
                self.assertIn(part, text, k)


if __name__ == "__main__":
    unittest.main()
