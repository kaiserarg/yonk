"""Offline tests for agent_pairs_replay.py: python3 -m unittest discover -s bench/runs"""

import json
import os
import sys
import tempfile
import tomllib
import unittest
from unittest import mock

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

    def test_trees_lists_a_pair_two_builds_merge_differently(self):
        work = os.path.join(self.tmp.name, "w4")
        os.makedirs(work)
        entry = pairs.load(self.config, "o/r+pairs")[0]
        pairs.prepare([entry], work, url="file://" + self.remote)

        def build(name, body):
            path = os.path.join(self.tmp.name, name)
            with open(path, "w") as f:
                f.write("#!/bin/sh\n# merge --marker-size L BASE OURS THEIRS PATH\n" + body)
            os.chmod(path, 0o755)
            return path

        conflict, ours = build("conflict", "exit 1\n"), build("ours", "exit 0\n")
        theirs = build("theirs", 'cat "$6" > "$5"\n')
        self.assertEqual(pairs.trees([entry], work, ours, ours)["changed"], [])
        for off, on, left in ((conflict, ours, ["a.py"]), (ours, theirs, [])):
            r = pairs.trees([entry], work, off, on)
            self.assertEqual((r["repo"], r["pairs"]), ("o/r+pairs", 1))
            self.assertEqual(r["changed"], [{"merge": entry["merge"], "paths": ["a.py"],
                                            "conflicted_off": left, "conflicted_on": []}])
        # Git would call a driver that isn't there a conflict in every file.
        with self.assertRaises(SystemExit):
            pairs.trees([entry], work, ours, os.path.join(self.tmp.name, "no-such-build"))

    def test_trees_does_not_quote_a_path_that_is_not_ascii(self):
        clone = os.path.join(self.tmp.name, "w5", "repos", "o-r-pairs")
        os.makedirs(clone)
        git(clone, "init", "--quiet")
        trees = []
        for text in (b"1", b"2"):
            blob = pairs.out(clone, "hash-object", "-w", "--stdin", data=text)
            trees.append(pairs.out(clone, "mktree", data=f"100644 blob {blob}\té.py\n".encode()))
        with mock.patch.object(pairs, "merge_tree", side_effect=[(t, []) for t in trees]):
            r = pairs.trees([{"repo": "o/r+pairs", "merge": "m", "parents": []}],
                            os.path.join(self.tmp.name, "w5"), sys.executable, sys.executable)
        self.assertEqual(r["changed"][0]["paths"], ["é.py"])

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


class CompareTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def run_dir(self, name, merges, status="ok", skipped=0, slug="o-r-pairs"):
        """A run directory with one repo; `merges` is {id: changes to a record}."""
        d = os.path.join(self.tmp.name, name)
        os.makedirs(d, exist_ok=True)
        records = [{"commit": c, "git_conflicted_files": ["a.ts", "b.ts"], "yonk_conflicted_files": ["a.ts"],
                    "conflicts_added": 0, "yonk_hunks": 2, "clean_diffs": [], **m} for c, m in merges.items()]
        with open(os.path.join(d, slug + ".bench.json"), "w") as f:
            json.dump({"summary": {"skipped": skipped}, "merges": records}, f)
        with open(os.path.join(d, slug + ".meta.json"), "w") as f:
            json.dump({"status": status, "error": None if status == "ok" else "boom"}, f)
        return d

    def test_every_kind_of_change_is_listed_and_counted(self):
        diff = [{"path": "c.ts", "git_matches_human": None, "yonk_matches_human": None}]
        cases = [
            # (off, on, the changes, the total row after its name)
            ({}, {}, [], (2, 1, 1, 0, 0, 2, 2)),
            ({}, {"yonk_conflicted_files": [], "yonk_hunks": 0},
             [("a.ts", "conflict to clean"), (None, "hunks 2 to 0")], (2, 1, 2, 0, 0, 2, 0)),
            ({}, {"yonk_conflicted_files": ["a.ts", "b.ts"], "yonk_hunks": 3},
             [("b.ts", "clean to conflict"), (None, "hunks 2 to 3")], (2, 1, 0, 0, 0, 2, 3)),
            # Git merges z.ts cleanly: an added conflict, not a lost removal.
            ({}, {"yonk_conflicted_files": ["a.ts", "z.ts"], "conflicts_added": 1},
             [("z.ts", "clean to conflict")], (2, 1, 1, 0, 1, 2, 2)),
            ({}, {"yonk_hunks": 1}, [(None, "hunks 2 to 1")], (2, 1, 1, 0, 0, 2, 1)),
            ({}, {"clean_diffs": diff}, [("c.ts", "clean text")], (2, 1, 1, 0, 0, 2, 2)),
            ({"clean_diffs": diff}, {}, [("c.ts", "clean text")], (2, 1, 1, 0, 0, 2, 2)),
        ]
        for off, on, want, total in cases:
            with self.subTest(on=on):
                a, b = self.run_dir("off", {"m1": off}), self.run_dir("on", {"m1": on})
                rows, changes = pairs.compare(a, b)
                self.assertEqual(changes, [("o-r-pairs", "m1", p, what) for p, what in want])
                self.assertEqual(rows, [("o-r-pairs", *total), ("total", *total)])
                text = pairs.compare_report(a, b)
                self.assertIn("| total | " + " | ".join(map(str, total)) + " |", text)
                self.assertEqual("| none |" in text, not want)

    def test_runs_that_cannot_be_compared_are_an_error(self):
        off = self.run_dir("off", {"m1": {}})
        for name, on in (
            ("merges", self.run_dir("on1", {"m2": {}})),
            ("one merge more", self.run_dir("on2", {"m1": {}, "m2": {}})),
            ("git conflicts", self.run_dir("on3", {"m1": {"git_conflicted_files": ["a.ts"]}})),
            ("failed", self.run_dir("on4", {"m1": {}}, status="error")),
            ("skipped", self.run_dir("on5", {"m1": {}}, skipped=1)),
            ("repos", self.run_dir("on6", {"m1": {}}, slug="o-s-pairs")),
        ):
            with self.subTest(name), self.assertRaises(SystemExit):
                pairs.compare(off, on)
        os.remove(os.path.join(off, "o-r-pairs.bench.json"))
        with self.assertRaises(SystemExit):
            pairs.compare(off, off)


if __name__ == "__main__":
    unittest.main()
