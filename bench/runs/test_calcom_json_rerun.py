"""The committed rerun of the three cal.com locale merges is what
docs/bench/AGENT_PRS.md publishes (bead yonk-e6txn).
Offline: python3 -m unittest discover -s bench/runs"""

import json
import os
import re
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
OLD = os.path.join(HERE, "20261223T132600Z-agent-prs-pairs")
MERGES = ["55ee17465b6c", "e08aa861ba54", "3ac4342a75d6"]


def read(*path):
    with open(os.path.join(*path), encoding="utf-8") as f:
        return f.read()


def verdict(merge, tool, path):
    return "conflict" if path in merge[f"{tool}_conflicted_files"] else "clean"


class RerunTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.record = json.loads(read(HERE, "20261224-calcom-json-rerun.json"))
        cls.path = cls.record["file"]
        cls.new = {m["commit"][:12]: m for m in cls.record["bench"]["merges"]}
        old = json.loads(read(OLD, "calcom-cal.com-pairs.bench.json"))
        cls.old = {m["commit"][:12]: m for m in old["merges"]}
        doc = read(ROOT, "docs", "bench", "AGENT_PRS.md")
        (cls.doc,) = [s for s in re.split(r"(?m)^## ", doc) if "yonk-e6txn" in s.split("\n")[0]]

    def rows(self, columns):
        """The doc's table rows that start with a merge and have `columns` cells."""
        cells = [[c.strip() for c in line.strip("|").split("|")]
                 for line in self.doc.split("\n") if line.startswith("| `")]
        return [[r[0].strip("`"), *r[1:]] for r in cells if len(r) == columns]

    def test_exactly_the_three_merges_ran(self):
        self.assertEqual(sorted(self.new), sorted(MERGES))
        corpus = {m["merge"] for m in tomllib.loads(read(OLD, "corpus.toml"))["merge"]}
        self.assertLessEqual({m["commit"] for m in self.new.values()}, corpus)
        summary = self.record["bench"]["summary"]
        self.assertEqual((summary["merges"], summary["skipped"]), (3, 0))
        self.assertEqual(self.record["prepare"]["missing"], [])
        self.assertEqual(self.record["prepare"]["base_differs"], [])
        self.assertEqual(self.record["extract_mismatches"], [])
        self.assertRegex(self.record["yonk_commit"], r"^[0-9a-f]{40}$")

    def test_git_conflicts_on_the_same_files_as_before(self):
        for m in MERGES:
            self.assertIn(self.path, self.new[m]["git_conflicted_files"], m)
            self.assertEqual(self.new[m]["git_conflicted_files"], self.old[m]["git_conflicted_files"], m)

    def test_published_before_and_after_is_the_record(self):
        want = [[m, verdict(self.new[m], "git", self.path), verdict(self.old[m], "yonk", self.path),
                 verdict(self.new[m], "yonk", self.path),
                 f"{self.old[m]['yonk_conflict_lines']}, {self.new[m]['yonk_conflict_lines']}"] for m in MERGES]
        self.assertEqual(self.rows(5), want)
        gone = [m for m in MERGES if verdict(self.new[m], "yonk", self.path) == "clean"]
        self.assertEqual("**The conflicts are not gone.**" in self.doc, not gone)

    def test_published_variants_are_the_record(self):
        want = [[v["merge"], v["variant"].replace("_", " "), v["result"]] for v in self.record["variants"]]
        self.assertEqual(self.rows(3), want)
        for v in self.record["variants"]:
            if v["variant"] == "unchanged":
                self.assertEqual(v["result"], verdict(self.new[v["merge"]], "yonk", self.path))
            if v["result"] == "clean":
                self.assertEqual(v["checks"]["wrong_keys"], 0, v)

    def test_no_merge_is_compared_with_a_human(self):
        bench = self.record["bench"]
        for d in (bench, *bench["merges"]):
            self.assertNotIn("human", d)
        self.assertEqual([k for k, v in bench["summary"].items() if k.endswith("_human") and v], [])


if __name__ == "__main__":
    unittest.main()
