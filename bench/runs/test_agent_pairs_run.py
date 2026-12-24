"""The committed agent-PR pairs runs are what docs/BENCHMARK.md publishes
(beads yonk-9pd6z and yonk-rk03r). Offline: python3 -m unittest discover -s bench/runs"""

import glob
import json
import os
import re
import sys
import tempfile
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.dirname(HERE))
import agent_pairs_replay as pairs  # noqa: E402
import aggregate  # noqa: E402

# The repos the first run left out.
LEFT_OUT = {"BerriAI/litellm", "getsentry/sentry", "grafana/grafana", "home-assistant/core", "microsoft/vscode"}


def run_dir(suffix):
    (d,) = glob.glob(os.path.join(HERE, "*" + suffix))
    return d


def read(*path):
    with open(os.path.join(*path), encoding="utf-8") as f:
        return f.read()


def section(text, title):
    """The `## ` section of a markdown file whose heading holds `title`."""
    (body,) = [s for s in re.split(r"(?m)^## ", text) if title in s.split("\n")[0]]
    return body


def left_out(corpus):
    """The repos the comment of a run's corpus.toml names as left out."""
    line = (re.findall(r"(?m)^#.*left out: (.*)\.$", corpus) or [""])[0]
    return {r.strip() for r in line.split(",") if r.strip()}


class RunChecks:
    """What holds for every committed run. A subclass sets the run directory,
    the bead in the heading of its BENCHMARK.md section, and the words in the
    heading of the AGENT_PRS.md section that has its loss table."""

    SUFFIX = BEAD = LOSSES = None

    @classmethod
    def setUpClass(cls):
        cls.run_dir = run_dir(cls.SUFFIX)
        cls.corpus = os.path.join(cls.run_dir, "corpus.toml")
        cls.files = pairs.load_run(cls.run_dir)
        cls.checks = json.loads(read(cls.run_dir, "checks.json"))
        cls.doc = section(read(ROOT, "docs", "BENCHMARK.md"), cls.BEAD)
        cls.losses = section(read(ROOT, "docs", "bench", "AGENT_PRS.md"), cls.LOSSES)
        cls.combined = json.loads(read(cls.run_dir + ".json"))

    def test_aggregate_reproduces_the_committed_json(self):
        with tempfile.TemporaryDirectory() as t:
            out = os.path.join(t, "out.json")
            stdout, sys.stdout = sys.stdout, open(os.devnull, "w")
            try:
                aggregate.main(["combine", self.corpus, self.run_dir, out, os.path.join(t, "out.md"),
                                "--tools", "git,yonk,weave,mergiraf"])
            finally:
                sys.stdout.close()
                sys.stdout = stdout
            got, want = json.loads(read(out)), json.loads(read(self.run_dir + ".json"))
        for d in (got, want):
            d.pop("generated_at")
            d.pop("notes", None)
        self.assertEqual(got, want)

    def test_published_total_is_the_run(self):
        run = self.combined
        # Every entry of the run's corpus was replayed or skipped; the section says how many, and which repos are left out.
        self.assertEqual(run["totals"]["merges"] + run["totals"]["skipped"], read(self.corpus).count("[[merge]]"))
        self.assertIn(f"{run['totals']['merges']} entries", " ".join(self.doc.split()))
        for repo in left_out(read(self.corpus)):
            self.assertIn(repo, self.doc)
        for tool, name in (("yonk", "Yonk"), ("weave", "weave 0.7.1"), ("mergiraf", "Mergiraf 0.20.0")):
            t = run["tools"]["totals"][tool]
            rows = [re.sub(r"[*,]", "", r) for r in re.findall(rf"(?m)^\| {re.escape(name)} \|.*$", self.doc)]
            want = f"| {name} | {t['conflicts_removed']} | {t['conflicts_removed'] * 1000 // t['git_conflicts'] / 10:g}% | {t['conflicts_added']} |"
            self.assertTrue(any(r.startswith(want) for r in rows), want)

    def test_published_split_and_losses_are_the_report(self):
        published = {re.sub(r"[*,]", "", l) for l in (self.doc + self.losses).split("\n")}
        for line in pairs.report(self.run_dir).split("\n"):
            self.assertIn(line, published)

    def test_no_pair_is_compared_with_a_human(self):
        for f in glob.glob(os.path.join(self.run_dir, "*-pairs*.bench.json")):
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


class FirstRunTest(RunChecks, unittest.TestCase):
    SUFFIX, BEAD, LOSSES = "-agent-prs-pairs", "yonk-9pd6z", "The losses by reason"

    def test_nothing_was_skipped_and_the_left_out_repos_are_named(self):
        self.assertEqual(self.combined["totals"]["skipped"], 0)
        self.assertEqual(left_out(read(self.corpus)), LEFT_OUT)

    def test_at_most_five_follow_ups_each_with_a_fixture_and_a_known_merge(self):
        body = section(read(ROOT, "docs", "bench", "AGENT_PRS.md"), "Follow-ups")
        items = re.findall(r"(?ms)^\d+\. .*?(?=^\d+\. |\Z)", body)
        self.assertTrue(1 <= len(items) <= 5, len(items))
        for item in items:
            (fixture,) = re.findall(r"fixtures/([\w-]+)", item)
            names = {n.split(".")[0] for n in os.listdir(os.path.join(self.run_dir, "fixtures", fixture))}
            self.assertLessEqual({"base", "ours", "theirs", "expected"}, names, fixture)
            (merge,) = re.findall(r"merge `([0-9a-f]{12})`", item)
            self.assertTrue(any(m.startswith(merge) and "yonk" in x["left"] for (m, _), x in self.files.items()), merge)


class LeftOutReposTest(RunChecks, unittest.TestCase):
    SUFFIX, BEAD, LOSSES = "-agent-prs-pairs-5-repos", "yonk-rk03r", "yonk-rk03r"

    def test_every_left_out_repo_is_run_or_named_as_missing(self):
        with open(self.corpus, "rb") as f:
            ran = {m["repo"].removesuffix(pairs.SUFFIX) for m in tomllib.load(f)["merge"]}
        missing = left_out(read(self.corpus))
        self.assertEqual(ran & missing, set())
        self.assertEqual(ran | missing, LEFT_OUT)

    def test_no_repo_is_partial(self):
        metas = glob.glob(os.path.join(self.run_dir, "*.meta.json"))
        with open(self.corpus, "rb") as f:
            slugs = {pairs.slug(m["repo"]) for m in tomllib.load(f)["merge"]}
        self.assertEqual({os.path.basename(m) for m in metas},
                         {s + t + ".meta.json" for s in slugs for t in ("", "@weave", "@mergiraf")})
        for m in metas:
            self.assertEqual(json.loads(read(m))["status"], "ok", m)

    def test_git_conflicts_match_the_corpus_for_every_pair(self):
        with open(self.corpus, "rb") as f:
            want = {m["merge"]: m["git_conflicts"] for m in tomllib.load(f)["merge"] if "git_conflicts" in m}
        got = dict.fromkeys(want, 0)
        for (merge, _), x in self.files.items():
            if x["git"] and merge in got:
                got[merge] += 1
        self.assertEqual(got, want)

    def test_the_section_states_the_skipped_count(self):
        self.assertIn(f"{self.combined['totals']['skipped']} skipped", " ".join(self.doc.split()))

    def test_every_yonk_removal_was_read_by_hand(self):
        read_ = {(c["merge"], c["path"]) for c in self.checks if c["tool"] == "yonk"}
        self.assertEqual(read_, set(pairs.removals(self.files, "yonk")))


if __name__ == "__main__":
    unittest.main()
