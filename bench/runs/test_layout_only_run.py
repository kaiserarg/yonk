"""The committed layout-only run is what docs/BENCHMARK.md publishes
(bead yonk-tn9j6). Offline: python3 -m unittest discover -s bench/runs"""

import glob
import json
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
import agent_pairs_replay as pairs  # noqa: E402
from test_agent_pairs_run import RUN as EARLIER, read, section  # noqa: E402

(RUN,) = glob.glob(os.path.join(HERE, "*-layout-only-rule"))
OFF, ON = os.path.join(RUN, "off"), os.path.join(RUN, "on")


class LayoutOnlyRunTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows, cls.changes = pairs.compare(OFF, ON)
        cls.trees = json.loads(read(RUN, "trees.json"))
        cls.doc = section(read(ROOT, "docs", "BENCHMARK.md"), "yonk-tn9j6")

    def test_published_tables_are_the_run(self):
        published = self.doc.split("\n")
        for line in pairs.compare_report(OFF, ON).split("\n"):
            self.assertIn(line, published)

    def test_both_builds_replayed_the_pairs_of_the_earlier_run(self):
        earlier = pairs.load_pair_runs(EARLIER)
        for d in (OFF, ON):
            run = pairs.load_pair_runs(d)
            self.assertEqual({r: set(m) for r, m in run.items()}, {r: set(m) for r, m in earlier.items()})
        git = pairs.tool_rows(pairs.load_run(EARLIER))["pairs"]["yonk"][0]
        self.assertEqual(self.rows[-1][:2], ("total", git))

    def test_whole_trees_cover_every_pair_and_agree_with_the_bench(self):
        self.assertEqual({pairs.slug(t["repo"]): t["pairs"] for t in self.trees},
                         {r: len(m) for r, m in pairs.load_pair_runs(ON).items()})
        changed = {(c["merge"], p) for t in self.trees for c in t["changed"] for p in c["paths"]}
        self.assertLessEqual({(m, p) for _, m, p, _ in self.changes if p}, changed)
        # The section says how many of all pairs differ.
        n = sum(len(t["changed"]) for t in self.trees)
        self.assertIn(f"{n} of {sum(t['pairs'] for t in self.trees)} pairs", self.doc)

    def test_every_changed_file_was_read(self):
        changed = {(m, p) for _, m, p, _ in self.changes if p}
        changed |= {(c["merge"], p) for t in self.trees for c in t["changed"] for p in c["paths"]}
        checks = json.loads(read(RUN, "checks.json"))
        for c in checks:
            self.assertIn(c["verdict"], ("right", "false_clean", "unsure"))
            self.assertTrue(c["reason"])
        self.assertEqual({(c["merge"], c["path"]) for c in checks}, changed)

    def test_no_pair_is_compared_with_a_human(self):
        for f in glob.glob(os.path.join(RUN, "o*", "*.bench.json")):
            d = json.loads(read(f))
            self.assertNotIn("human", d, f)
            self.assertEqual([k for k, v in d["summary"].items() if k.endswith("_human") and v], [], f)


if __name__ == "__main__":
    unittest.main()
