"""Tests for bench/main-breaks. No network:

    python3 -m unittest discover -s bench/main-breaks
"""

import contextlib
import importlib.util
import io
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))


def load(name):
    spec = importlib.util.spec_from_file_location("mb_" + name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    sys.modules["mb_" + name] = mod
    spec.loader.exec_module(mod)
    return mod


collect, report = load("collect"), load("report")
SHA = re.compile(r"^[0-9a-f]{40}$")


class SavedData(unittest.TestCase):
    """What is committed under data/, against the acceptance criteria."""

    @classmethod
    def setUpClass(cls):
        cls.d = report.load()
        with open(os.path.join(HERE, "README.md"), encoding="utf-8") as f:
            cls.readme = f.read()

    # Criterion 1: a script rebuilds both tables from the saved data.
    def test_readme_is_what_the_script_makes_of_the_data(self):
        self.assertEqual(report.main(["--check"]), 0)
        for title in ("## 1. Real breaks", "## 2. Ordinary merges"):
            self.assertIn(title, self.readme)

    def test_the_numbers_in_the_text_are_the_ones_in_the_tables(self):
        text = " ".join(self.readme.split(report.START)[0].split() + self.readme.split(report.END)[1].split())
        kept = report.outcomes_of(self.d, report.kept(self.d))
        n = {k: sum(o == k for _, o in kept) for k in ("flagged", "conflict", "missed", "error")}
        catchable = sum(self.d["outcomes"][v["sha"]].get("catchable", False) for v, _ in kept)
        verdict = report.judged(self.d)
        wrong = {m for _, m, i, f in report.sample_findings(self.d)
                 if f["kind"] != "both-edited" and verdict[m, i] == "wrong"}
        runs = [b for r in self.d["repos"].values() for b in r["checks"]["breaks"] if b["status"] == "ok"]
        sample = [m for r in self.d["repos"].values() for m in r["sample"]["merges"]]
        self.assertTrue(all(b["same_tree"] for b in runs))
        for want in (f"flags {n['flagged']} of {len(kept)} real breaks",
                     f"wrongly fails {len(wrong)} of {len(sample)} ordinary merges",
                     f"In {n['conflict']} more breaks", f"Of the {n['missed']} it misses, {catchable} look catchable",
                     f"({len(report.wider(self.d))} breaks)",
                     f"all {len(runs)} breaks that ran and {sum(m['same_tree'] for m in sample)} of the {len(sample)}"):
            self.assertIn(want, text)

    # Criterion 2: every kept break links to its commits and says why.
    def test_every_kept_break_has_commits_links_evidence_and_a_reason(self):
        kept = report.kept(self.d)
        self.assertTrue(kept)
        for v in kept + report.wider(self.d):
            with self.subTest(v["sha"]):
                for k in ("first", "second", "repair"):
                    self.assertRegex(v[k], SHA)
                self.assertEqual(len({v["first"], v["second"], v["repair"]}), 3)
                self.assertTrue(v["reason"] and v["file"])
                self.assertTrue(self.d["outcomes"][v["sha"]]["why"])
        for v in kept:
            with self.subTest(v["sha"]):
                self.assertTrue(v["symbol"] and v["evidence_first"] and v["evidence_second"])
                for k in ("first", "second", "repair"):
                    self.assertIn(f"https://github.com/{v['repo']}/commit/{v[k]}", self.readme)

    def test_outcomes_match_the_saved_runs(self):
        checks = {b["candidate"]: b for r in self.d["repos"].values() for b in r["checks"]["breaks"]}
        pairs = {v["sha"]: v for v in report.kept(self.d) + report.wider(self.d)}
        self.assertEqual(set(checks), set(pairs))
        self.assertEqual(set(self.d["outcomes"]), set(pairs))
        for sha, o in self.d["outcomes"].items():
            with self.subTest(sha):
                c = checks[sha]
                if c["status"] != "ok":
                    self.assertFalse(o["flagged"])
                    continue
                stops = [f for f in c["findings"] if f["kind"] != "both-edited"]
                if o["flagged"]:
                    self.assertTrue(stops)
                self.assertEqual(bool(o.get("conflict")), pairs[sha]["file"] in c["conflicts"])

    def test_every_candidate_read_has_a_known_cause(self):
        causes = set(self.d["config"]["rules"]["causes"])
        self.assertEqual(causes, set(report.CAUSES))
        for v in self.d["verdicts"]:
            self.assertIn(v["cause"], causes)
            self.assertTrue(v["reason"])
        self.assertEqual(len({v["sha"] for v in self.d["verdicts"]}), len(self.d["verdicts"]))

    def test_the_candidates_read_are_the_ones_the_stop_rule_names(self):
        stop = self.d["config"]["stop"]
        kept, rounds = 0, 0
        while kept < stop["target"] and rounds < stop["max_rounds"]:
            rounds += 1
            kept = sum(v["round"] <= rounds for v in report.kept(self.d))
        want = {x["sha"] for r in self.d["repos"].values() for g, n in (("repair", "repairs"), ("revert", "reverts"))
                for x in r["candidates"][g][:rounds * stop[n]]}
        self.assertEqual({v["sha"] for v in self.d["verdicts"]}, want)

    def test_every_sample_finding_has_one_judgement(self):
        want = sorted((m, i) for _, m, i, _ in report.sample_findings(self.d))
        self.assertEqual(sorted((j["merge"], j["index"]) for j in self.d["judgements"]), want)
        kinds = {(m, i): f for _, m, i, f in report.sample_findings(self.d)}
        for j in self.d["judgements"]:
            self.assertIn(j["verdict"], ("right", "wrong", "unclear"))
            self.assertTrue(j["reason"])
            self.assertEqual((j["kind"], j["symbol"]), tuple(kinds[j["merge"], j["index"]][k] for k in ("kind", "symbol")))

    # Criterion 3: each missed break that looks catchable has its own bead.
    def test_every_missed_break_says_whether_it_is_catchable(self):
        for v, o in report.outcomes_of(self.d, report.kept(self.d)):
            if o != "missed":
                continue
            with self.subTest(v["sha"]):
                note = self.d["outcomes"][v["sha"]]
                self.assertIsInstance(note["catchable"], bool)
                self.assertTrue(note["catchable_why"])

    def test_every_catchable_miss_has_a_bead(self):
        missing = [v["sha"][:12] for v, o in report.outcomes_of(self.d, report.kept(self.d))
                   if o == "missed" and self.d["outcomes"][v["sha"]]["catchable"]
                   and not re.match(r"^yonk-", self.d["outcomes"][v["sha"]].get("bead", ""))]
        self.assertEqual(missing, [], "file these as beads and put the ids in data/outcomes.toml")

    def test_all_data_was_made_with_these_rules(self):
        want = collect.config_hash()
        yonk = set()
        for repo, r in self.d["repos"].items():
            for name, doc in r.items():
                self.assertEqual((doc["config"], doc["repo"]), (want, repo), name)
            yonk.add(r["checks"]["yonk"])
        self.assertEqual(len(yonk), 1)

    def test_the_sample_is_complete_and_in_seeded_order(self):
        rules = self.d["config"]["rules"]
        merges = []
        pairs = {v["second"] for v in report.kept(self.d) + report.wider(self.d)}
        for repo, r in self.d["repos"].items():
            shas = [m["merge"] for m in r["sample"]["merges"]]
            self.assertEqual(shas, [s["merge"] for s in r["checks"]["sample"]])
            self.assertEqual(shas, sorted(shas, key=lambda s: collect.order_key(rules["seed"], repo, s)))
            self.assertFalse(pairs & set(shas))
            for m in r["sample"]["merges"]:
                self.assertNotEqual(m["base"], m["merge_base"])
            merges += shas
        self.assertEqual(len(set(merges)), rules["sample_per_repo"] * len(self.d["repos"]))

    def test_no_address_and_no_at_sign_in_what_is_quoted(self):
        self.assertNotIn("@", self.readme.split(report.START)[1].split(report.END)[0])
        for r in self.d["repos"].values():
            for c in r["candidates"]["repair"] + r["candidates"]["revert"]:
                self.assertNotIn("@", c["title"])


class Tables(unittest.TestCase):
    """The tables of a small made-up data set, cell by cell."""

    @staticmethod
    def data():
        def v(n, cause, **kw):
            return {"repo": "o/r", "sha": n * 40, "group": "repair", "cause": cause, "reason": "why", "first": "1" * 40,
                    "second": "2" * 40, "repair": n * 40, "file": "a.py", "symbol": "f", **kw}
        ok = {"status": "ok", "findings": [], "conflicts": []}
        bad = {"kind": "broken-reference", "symbol": "f"}
        return {
            "config": {}, "judgements": [
                {"merge": "m1", "index": 0, "verdict": "wrong"}, {"merge": "m1", "index": 1, "verdict": "right"},
                {"merge": "m1", "index": 2, "verdict": "right"}],
            "verdicts": [v("a", "two_changes"), v("b", "two_changes"), v("c", "two_changes"), v("d", "two_changes"),
                         v("e", "config", two_changes=True), v("f", "not_a_break")],
            "outcomes": {n * 40: {"flagged": n in "ad", "conflict": n == "b", "why": "w", "catchable": False}
                         for n in "abcde"},
            "repos": {"o/r": {
                "candidates": {"first_parent_commits": 9, "matched": {"repair": 7, "revert": 0},
                               "dropped": {"old_target": 0, "nothing_in_window": 1},
                               "repair": [{}] * 6, "revert": []},
                "sample": {},
                "checks": {"breaks": [{"candidate": n * 40, **ok} for n in "abce"] +
                                     [{"candidate": "d" * 40, "status": "error", "error": "exit 1"}],
                           "sample": [{"merge": "m1", **ok, "findings": [bad, bad, {"kind": "both-edited", "symbol": "g"}]},
                                      {"merge": "m2", **ok}, {"merge": "m3", "status": "error", "error": "timeout"}]}}}}

    def test_breaks_an_error_is_never_a_miss_nor_a_hit(self):
        out = report.breaks_table(self.data())
        self.assertEqual(out[2], "| o/r | 4 | 1 | 1 | 1 | 1 | 1/4 (25%) |")
        self.assertEqual(out[3], "| **All** | 4 | 1 | 1 | 1 | 1 | **1/4 (25%)** |")
        self.assertIn("1/5 (20%) flagged (1 conflict, 2 missed, 1 error)", out[-1])

    def test_sample_counts_both_edited_apart(self):
        out = report.sample_table(self.data())
        self.assertEqual(out[2], "| o/r | 3 | 1 | 1 | 2 | 1 | 1 | 1 |")
        self.assertIn("**1/2 (50%)**", out[-1])
        self.assertEqual(report.kinds_table(self.data())[2:],
                         ["| `both-edited` (does not fail the check) | 1 | 1 | 0 | 0 |",
                          "| `broken-reference` | 2 | 1 | 1 | 0 |"])

    def test_causes_leave_out_what_was_no_break(self):
        out = report.causes_table(self.data())
        self.assertEqual(out[2], "| Two changes that don't fit together | 4 | 0 | 4 | 4/5 (80%) |")
        self.assertEqual(out[-4:-2], ["| Not a break | 1 | 0 | 1 |  |", "| **All read** | 6 | 0 | 6 |  |"])

    def test_check_fails_on_a_stale_readme(self):
        with tempfile.TemporaryDirectory() as t:
            os.symlink(os.path.join(HERE, "data"), os.path.join(t, "data"))
            os.symlink(os.path.join(HERE, "repos.toml"), os.path.join(t, "repos.toml"))
            with open(os.path.join(t, "README.md"), "w") as f:
                f.write(f"head\n{report.START}\nold\n{report.END}\ntail\n")
            with contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(report.main(["--check"], t), 1)
            self.assertEqual(report.main([], t), 0)
            self.assertEqual(report.main(["--check"], t), 0)
            with open(os.path.join(t, "README.md")) as f:
                text = f.read()
            self.assertTrue(text.startswith("head\n") and text.endswith("\ntail\n"))


class Rules(unittest.TestCase):
    def setUp(self):
        self.groups = collect.compile_groups(collect.load_config())

    def test_which_messages_are_candidates(self):
        for message, want in [
            ("Fix CI (#1)", "repair"), ("[chore] fix main (#1)", "repair"), ("fix: broken build on main", "repair"),
            ("fix(core)!: type errors", "repair"), ("Merge pull request #1 from a/b\n\nFix build", "repair"),
            ("Add x\n\nThis was a semantic conflict with #2", "repair"), ("Add x\n\n#3 broke main", "repair"),
            ('Revert "Fix CI" (#2)', "revert"), ("[chore] Reverts x", "revert"),
            ("Fix the cache (#1)", None), ("Add maintenance mode", None), ("Merge pull request #1 from a/fix-ci\n\nAdd x", None),
        ]:
            with self.subTest(message):
                self.assertEqual(collect.group_of(message, self.groups), want)

    def commit(self, n, hours, message, files):
        return {"sha": f"{n:040x}", "parents": [], "time": 1_750_000_000 + int(hours * 3600), "message": message, "files": files}

    def scan(self, *chain):
        got = collect.scan_commits(list(chain), collect.load_config(), "o/r")
        return [x["sha"][-1] for x in got["repair"]], [x["sha"][-1] for x in got["revert"]], got

    def test_the_window_is_48_hours_inclusive(self):
        old = self.commit(1, 0, "Add a (#1)", ["a"])
        self.assertEqual(self.scan(old, self.commit(2, 48, "Fix CI", ["a"]))[0], ["2"])
        self.assertEqual(self.scan(old, self.commit(2, 48.01, "Fix CI", ["a"]))[0], [])
        self.assertEqual(self.scan(old, self.commit(2, 1, "Fix CI", ["b"]))[0], [])

    def test_a_revert_goes_by_its_target(self):
        old, near = self.commit(1, 0, "Add a (#1)", ["a"]), self.commit(2, 99, "Add b (#2)", ["a"])
        by_sha = self.commit(3, 100, f'Revert "Add a (#1)" (#3)\n\nThis reverts commit {old["sha"]}.', ["a"])
        self.assertEqual(self.scan(old, near, by_sha)[1], [])
        by_pr = self.commit(3, 100, 'Revert "Add b" (#3)\n\nReverts o/r#2', ["z"])
        _, reverts, got = self.scan(old, near, by_pr)
        self.assertEqual((reverts, got["revert"][0]["target"]), (["3"], near["sha"]))


def sh(repo, *args, when=None):
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
    if when:
        env.update(GIT_AUTHOR_DATE=f"{when} +0000", GIT_COMMITTER_DATE=f"{when} +0000")
    p = subprocess.run(["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args],
                       check=True, capture_output=True, text=True, env=env)
    return p.stdout.strip()


class TempRepo(unittest.TestCase):
    """main: base - A(#1) - squash of B(#2) - merge of C(#3); B and C left main at base."""

    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.dir = t.name
        self.repo = os.path.join(t.name, "r")
        subprocess.run(["git", "init", "-q", "-b", "main", self.repo], check=True)
        self.base = self.commit("base", base="1\n")
        for name, n in (("b", 2), ("c", 3)):
            sh(self.repo, "checkout", "-q", "-b", name, self.base)
            setattr(self, name, self.commit(f"work {name}", **{name: "x\n"}))
            sh(self.repo, "update-ref", f"refs/yonk/pull/{n}", "HEAD")
        sh(self.repo, "checkout", "-q", "main")
        self.first = self.commit("Add a (#1)", a="x\n")
        self.squash = self.commit("Add b (#2)", b="x\n")
        sh(self.repo, "merge", "-q", "--no-ff", "-m", "Merge pull request #3 from o/c\n\nAdd c", "c")
        self.merge = sh(self.repo, "rev-parse", "HEAD")

    def commit(self, message, **files):
        for name, text in files.items():
            with open(os.path.join(self.repo, name), "w") as f:
                f.write(text)
        sh(self.repo, "add", "-A")
        sh(self.repo, "commit", "-q", "--allow-empty", "-m", message)
        return sh(self.repo, "rev-parse", "HEAD")

    def test_a_squash_and_a_merge_resolve_to_base_and_head(self):
        for landed, base, head, kind in ((self.squash, self.first, self.b, "squash"), (self.merge, self.squash, self.c, "merge")):
            r = collect.resolve(self.repo, landed, fetch_head=False)
            self.assertEqual((r["base"], r["head"], r["merge_base"], r["kind"]), (base, head, self.base, kind))
            self.assertTrue(collect.tree_matches(self.repo, r))

    def test_what_does_not_resolve_says_why(self):
        r = collect.resolve(self.repo, self.first, fetch_head=False)
        self.assertEqual(r["unresolved"], "no pull request head")
        plain = self.commit("no number", z="1\n")
        self.assertEqual(collect.resolve(self.repo, plain)["unresolved"], "not a pull request merge")

    def test_a_branch_that_has_the_first_change_is_no_pair(self):
        self.assertFalse(collect.in_history(self.repo, self.first, self.b))
        sh(self.repo, "checkout", "-q", "b")
        sh(self.repo, "merge", "-q", "-m", "update", self.first)
        self.assertTrue(collect.in_history(self.repo, self.first, "b"))

    def test_walk_reads_first_parents_and_odd_messages(self):
        odd = self.commit("odd \x01\x02 message", y="1\n")
        chain = collect.walk(self.repo, "main", 0, 1 << 40)
        self.assertEqual([c["sha"] for c in chain], [self.base, self.first, self.squash, self.merge, odd])
        self.assertEqual(chain[3]["files"], ["c"])
        self.assertIn("\x01\x02", chain[-1]["message"])

    def test_the_sample_skips_kept_breaks_and_heads_it_can_not_find(self):
        cfg = {"rules": {"since": __import__("datetime").datetime(2000, 1, 1), "seed": "s", "sample_per_repo": 5}}
        chain = collect.walk(self.repo, "main", 0, 1 << 40)
        got = collect.pick_sample(self.repo, chain, cfg, "o/r", {self.merge}, fetch_head=False)
        self.assertEqual([m["merge"] for m in got["merges"]], [self.squash])
        self.assertEqual({(s["merge"], s["reason"]) for s in got["skipped"]},
                         {(self.merge, "kept break"), (self.first, "no pull request head")})

    def tool(self, body):
        path = os.path.join(self.dir, "yonk")
        with open(path, "w") as f:
            f.write("#!/bin/sh\n" + body)
        os.chmod(path, os.stat(path).st_mode | stat.S_IXUSR)
        return path

    def run_check(self, body, **kw):
        return collect.run_check(self.repo, self.tool(body), collect.resolve(self.repo, self.squash, fetch_head=False), **kw)

    def test_only_exit_0_and_2_with_json_are_results(self):
        doc = json.dumps({"findings": [], "conflicts": ["a"], "files": 2})
        for code in (0, 2):
            r = self.run_check(f"echo '{doc}'; exit {code}\n")
            self.assertEqual((r["status"], r["exit"], r["conflicts"]), ("ok", code, ["a"]))
        r = self.run_check(f"echo '{doc}'; echo oops >&2; exit 1\n")
        self.assertEqual((r["status"], r["error"]), ("error", "exit 1: oops"))
        self.assertEqual(self.run_check("echo no\n")["error"], "bad JSON")
        self.assertEqual(self.run_check("exec sleep 9\n", timeout=0.2)["error"], "timeout after 0.2 s")

    def test_a_retry_keeps_only_finished_runs_of_the_same_yonk(self):
        path = os.path.join(self.dir, "checks.json")
        ok = {"status": "ok", "exit": 0, "files": 1, "findings": [], "conflicts": []}
        collect.write_json(path, {"config": collect.config_hash(), "yonk": "y", "breaks": [{"merge": "a", "pr": 1, **ok}],
                                  "sample": [{"merge": "b", "status": "error", "error": "exit -9: "}]})
        self.assertEqual(collect.good_results(path, "y"), {"a": ok})
        self.assertEqual(collect.good_results(path, "other"), {})

    def test_a_missing_file_content_is_an_error_not_a_clean_result(self):
        blob = sh(self.repo, "rev-parse", f"{self.b}:b")
        path = os.path.join(self.repo, ".git", "objects", blob[:2], blob[2:])
        os.chmod(os.path.dirname(path), 0o755)
        os.remove(path)
        r = self.run_check("echo '{\"findings\": [], \"conflicts\": [], \"files\": 0}'\n")
        self.assertEqual((r["status"], r["error"]), ("error", "1 objects missing"))


if __name__ == "__main__":
    unittest.main()
