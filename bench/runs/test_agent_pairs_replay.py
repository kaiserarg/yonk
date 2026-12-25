"""Offline tests for agent_pairs_replay.py: python3 -m unittest discover -s bench/runs"""

import json
import os
import sys
import tempfile
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.dirname(HERE))
import agent_pairs_replay as pairs  # noqa: E402
import aggregate  # noqa: E402
from test_agent_prs_replay import commit, git  # noqa: E402


class PairsTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        t = self.tmp.name
        self.remote = os.path.join(t, "remote")
        os.makedirs(self.remote)
        git(self.remote, "init", "--quiet")
        for k in ("allowAnySHA1InWant", "allowFilter"):
            git(self.remote, "config", f"uploadpack.{k}", "true")
        base = commit(self.remote, {"a.py": "x = 1\n"}, "base")
        ours = commit(self.remote, {"a.py": "x = 2\n"}, "ours", [base])
        theirs = commit(self.remote, {"a.py": "x = 3\n"}, "theirs", [base])
        git(self.remote, "update-ref", "HEAD", base)
        git(self.remote, "update-ref", "refs/pull/1/head", ours)
        git(self.remote, "update-ref", "refs/pull/2/head", theirs)
        self.base, self.heads = base, [ours, theirs]
        self.src = os.path.join(t, "corpus.toml")
        with open(self.src, "w") as f:
            f.write(
                '[[merge]]\nrepo = "o/r"\nlang = "python"\nagent = "codex"\nkind = "squash"\npr = 9\n'
                f'merge = "{ours}"\nparents = ["{base}", "{ours}"]\nbase = "{base}"\nsignal = "x"\n'
            )
            for prs, second, b in (([1, 2], theirs, base), ([1, 3], theirs, base),
                                   ([1, 4], "0" * 39 + "1", base), ([1, 5], theirs, ours)):
                f.write(
                    f'\n[[pair]]\nrepo = "o/r"\nlang = "python"\nkind = "pair"\nprs = {prs}\n'
                    f'agents = ["codex", "cursor"]\nparents = ["{ours}", "{second}"]\nbase = "{b}"\ngit_conflicts = 1\n'
                )
        self.config = os.path.join(t, "all.toml")
        pairs.write_corpus(self.src, self.config)

    def test_corpus_keeps_merges_and_adds_pairs_as_another_repo(self):
        with open(self.src, "rb") as a, open(self.config, "rb") as b:
            src, got = tomllib.load(a), tomllib.load(b)["merge"]
        self.assertEqual(got[:1], src["merge"])
        self.assertEqual([m["prs"] for m in got[1:]], [p["prs"] for p in src["pair"]])
        # Two pairs with the same heads still get two ids, and bench/run.sh can list them.
        self.assertEqual(len({m["merge"] for m in got}), len(got))
        self.assertEqual([(r["name"], r["slug"], r["url"], r["max_merges"]) for r in aggregate.load_repos(self.config)],
                         [("o/r", "o-r", "https://github.com/o/r", 1),
                          ("o/r+pairs", "o-r-pairs", "https://github.com/o/r", 4)])

    def test_corpus_only_keeps_the_merges_and_pairs_of_the_named_repos(self):
        both, got = os.path.join(self.tmp.name, "both.toml"), os.path.join(self.tmp.name, "only.toml")
        with open(self.src) as f:
            text = f.read()
        with open(both, "w") as f:
            f.write(text + "\n" + text.replace('"o/r"', '"o/other"'))
        self.assertEqual(pairs.main(["corpus", "--corpus", both, "--out", got, "--only", "o/r"]), 0)
        with open(got) as a, open(self.config) as b:
            self.assertEqual(a.read(), b.read())
        # Naming every repo is the same as no --only.
        pairs.write_corpus(both, self.config)
        pairs.write_corpus(both, got, ["o/other", "o/r"])
        with open(got) as a, open(self.config) as b:
            self.assertEqual(a.read(), b.read())
        for only in (["o/r", "o/typo"], ["o/r+pairs"], []):
            with self.assertRaises(SystemExit):
                pairs.write_corpus(both, got, only)

    def test_prepare_makes_the_listed_commits_and_reports_what_is_missing(self):
        entries = pairs.load(self.config, "o/r+pairs")
        for work in ("w1", "w2"):  # the same shas in two clones
            work = os.path.join(self.tmp.name, work)
            os.makedirs(work)
            r = pairs.prepare(entries, work, url="file://" + self.remote)
            clone = os.path.join(work, "repos", "o-r-pairs")
            self.assertEqual([m["prs"] for m in r["missing"]], [[1, 4]])
            self.assertEqual(r["base_differs"], [{"prs": [1, 5], "recorded": self.heads[0], "found": self.base}])
            for e in entries:
                self.assertEqual(git(clone, "cat-file", "-t", e["merge"]), "commit")
            self.assertEqual(git(clone, "rev-parse", entries[0]["merge"] + "^1", entries[0]["merge"] + "^2").split(), self.heads)
            with open(os.path.join(work, "o-r-pairs.prepare.json")) as f:
                self.assertEqual(json.load(f), r)

    def test_prepare_fetches_the_listed_commits_of_a_plain_repo(self):
        work = os.path.join(self.tmp.name, "w3")
        os.makedirs(work)
        entries = pairs.load(self.config, "o/r")
        self.assertNotIn("url", entries[0])
        r = pairs.prepare(entries, work, url="file://" + self.remote)
        self.assertEqual((r["entries"], r["missing"], r["base_differs"]), (1, [], []))
        self.assertEqual(git(os.path.join(work, "repos", "o-r"), "cat-file", "-t", entries[0]["merge"]), "commit")

    def test_strip_leaves_no_human_comparison_in_pairs_only(self):
        doc = {
            "summary": {"merges": 1, "matches_human": 2, "differs_from_human": 3, "removed_differ_human": 3},
            "human": {"differs_from_human": 3},
            "merges": [{"commit": "c", "yonk_matches_human": False}],
        }
        names = ("o-r-pairs.bench.json", "o-r-pairs@weave.bench.json", "o-r.bench.json")
        for n in names:
            with open(os.path.join(self.tmp.name, n), "w") as f:
                json.dump(doc, f)
        self.assertEqual(pairs.strip(self.tmp.name), 2)
        for n in names[:2]:
            with open(os.path.join(self.tmp.name, n)) as f:
                got = json.load(f)
            self.assertNotIn("human", got)
            self.assertEqual(got["summary"], {"merges": 1, "matches_human": 0, "differs_from_human": 0,
                                              "removed_differ_human": 0})
            self.assertIsNone(got["merges"][0]["yonk_matches_human"])
            self.assertEqual(aggregate.tool_counts(got)["differs_from_human"], 0)
        with open(os.path.join(self.tmp.name, names[2])) as f:
            self.assertEqual(json.load(f), doc)

    def test_report_counts_removals_samples_and_losses(self):
        d = self.tmp.name
        os.rename(self.config, os.path.join(d, "corpus.toml"))
        merge = pairs.load(os.path.join(d, "corpus.toml"), "o/r+pairs")[0]["merge"]

        def bench(tool, left, **extra):
            rec = {"commit": merge, "git_conflicted_files": ["a.py", "b.json"], "yonk_conflicted_files": left}
            rec["why"] = extra.pop("why", [])
            rec["caught_break_files"] = extra.pop("caught", [])
            with open(os.path.join(d, f"o-r-pairs{tool}.bench.json"), "w") as f:
                json.dump({"merges": [rec], **extra}, f)

        bench("", ["a.py", "c.py", "d.py"], caught=["d.py"], why=[{"path": "a.py", "reason": "delete_vs_edit", "detail": None}])
        bench("@weave", [], false_clean_suspects=[{"commit": merge, "path": "b.json"}])
        bench("@mergiraf", ["a.py", "b.json"])
        files = pairs.load_run(d)
        rows = pairs.tool_rows(files)
        # git conflicts, removed, added over git, caught breaks, flagged
        self.assertEqual(rows["pairs"], {"yonk": (2, 1, 1, 1, 0), "weave": (2, 2, 0, 0, 1), "mergiraf": (2, 0, 0, 0, 0)})
        self.assertEqual(rows["code"]["weave"], (1, 1, 0, 0, 0))
        self.assertEqual(rows["merges"]["yonk"], (0, 0, 0, 0, 0))
        # Flagged files come first and are never left out.
        self.assertEqual(pairs.sample(files, "weave", n=0, all_below=0), [(merge, "b.json")])
        self.assertEqual(pairs.sample(files, "weave"), [(merge, "b.json"), (merge, "a.py")])
        checks = [{"tool": "weave", "merge": merge, "path": "a.py", "verdict": "right"}]
        self.assertEqual(pairs.losses(files, checks), [(("delete_vs_edit", None), {
            "files": [("o/r+pairs", merge, "a.py")], "weave": 1, "mergiraf": 0,
            "right": 1, "false_clean": 0, "unsure": 0})])


if __name__ == "__main__":
    unittest.main()
