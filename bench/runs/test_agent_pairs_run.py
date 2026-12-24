"""The committed agent-PR pairs run is what docs/BENCHMARK.md publishes
(bead yonk-9pd6z). Offline: python3 -m unittest discover -s bench/runs"""

import glob
import json
import os
import re
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.dirname(HERE))
import agent_pairs_replay as pairs  # noqa: E402
import aggregate  # noqa: E402

(RUN,) = glob.glob(os.path.join(HERE, "*-agent-prs-pairs"))
CORPUS = os.path.join(RUN, "corpus.toml")


def read(*path):
    with open(os.path.join(*path), encoding="utf-8") as f:
        return f.read()


def section(text, title):
    """The `## ` section of a markdown file whose heading holds `title`."""
    (body,) = [s for s in re.split(r"(?m)^## ", text) if title in s.split("\n")[0]]
    return body


class RunTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files = pairs.load_run(RUN)
        cls.checks = json.loads(read(RUN, "checks.json"))
        cls.doc = section(read(ROOT, "docs", "BENCHMARK.md"), "yonk-9pd6z")

    def test_aggregate_reproduces_the_committed_json(self):
        with tempfile.TemporaryDirectory() as t:
            out = os.path.join(t, "out.json")
            stdout, sys.stdout = sys.stdout, open(os.devnull, "w")
            try:
                aggregate.main(["combine", CORPUS, RUN, out, os.path.join(t, "out.md"),
                                "--tools", "git,yonk,weave,mergiraf"])
            finally:
                sys.stdout.close()
                sys.stdout = stdout
            got, want = json.loads(read(out)), json.loads(read(RUN + ".json"))
        for d in (got, want):
            d.pop("generated_at")
            d.pop("notes", None)
        self.assertEqual(got, want)

    def test_published_total_is_the_run(self):
        run = json.loads(read(RUN + ".json"))
        # Every entry of the run's corpus was replayed; the section says how many, and which repos are left out.
        self.assertEqual((run["totals"]["merges"], run["totals"]["skipped"]), (read(CORPUS).count("[[merge]]"), 0))
        self.assertIn(f"{run['totals']['merges']}\nentries", self.doc)
        for repo in re.findall(r"[\w.-]+/[\w.-]+(?=[,.]|$)", (re.findall(r"left out: (.*)\.", read(CORPUS)) or [""])[0]):
            self.assertIn(repo.rstrip("."), self.doc)
        for tool, name in (("yonk", "Yonk"), ("weave", "weave 0.7.1"), ("mergiraf", "Mergiraf 0.20.0")):
            t = run["tools"]["totals"][tool]
            rows = [re.sub(r"[*,]", "", r) for r in re.findall(rf"(?m)^\| {re.escape(name)} \|.*$", self.doc)]
            want = f"| {name} | {t['conflicts_removed']} | {t['conflicts_removed'] * 1000 // t['git_conflicts'] / 10:g}% | {t['conflicts_added']} |"
            self.assertTrue(any(r.startswith(want) for r in rows), want)

    def test_published_split_and_losses_are_the_report(self):
        published = {re.sub(r"[*,]", "", l) for l in (self.doc + read(ROOT, "docs", "bench", "AGENT_PRS.md")).split("\n")}
        for line in pairs.report(RUN).split("\n"):
            self.assertIn(line, published)

    def test_no_pair_is_compared_with_a_human(self):
        for f in glob.glob(os.path.join(RUN, "*-pairs*.bench.json")):
            d = json.loads(read(f))
            self.assertNotIn("human", d, f)
            self.assertEqual([v for k, v in d["summary"].items() if k.endswith("_human") and v], [], f)

    def test_hand_checks_cover_the_sample_and_every_flagged_file(self):
        got = {}
        for c in self.checks:
            self.assertIn(c["verdict"], ("right", "false_clean", "unsure"))
            self.assertTrue(c["reason"])
            key = (c["merge"], c["path"])
            self.assertIn(key, pairs.removals(self.files, c["tool"]))
            got.setdefault(c["tool"], []).append(key)
        for t in pairs.TOOLS:
            self.assertEqual(len(got[t]), len(set(got[t])))
            self.assertEqual(set(pairs.sample(self.files, t)) - set(got[t]), set(), t)
            self.assertGreaterEqual(len(got[t]), min(30, len(pairs.removals(self.files, t))))

    def test_at_most_five_follow_ups_each_with_a_fixture_and_a_known_merge(self):
        body = section(read(ROOT, "docs", "bench", "AGENT_PRS.md"), "Follow-ups")
        items = re.findall(r"(?ms)^\d+\. .*?(?=^\d+\. |\Z)", body)
        self.assertTrue(1 <= len(items) <= 5, len(items))
        for item in items:
            (fixture,) = re.findall(r"fixtures/([\w-]+)", item)
            names = {n.split(".")[0] for n in os.listdir(os.path.join(RUN, "fixtures", fixture))}
            self.assertLessEqual({"base", "ours", "theirs", "expected"}, names, fixture)
            (merge,) = re.findall(r"merge `([0-9a-f]{12})`", item)
            self.assertTrue(any(m.startswith(merge) and "yonk" in x["left"] for (m, _), x in self.files.items()), merge)


if __name__ == "__main__":
    unittest.main()
