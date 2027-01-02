"""The 2026-12-30 replay of every conflicted file of the agent-PR corpus has its
section in docs/BENCHMARK.md. replay.json and checks.json of that run hold it;
the verdicts on results with unchanged bytes are those of the 2026-12-25 run.
Offline: python3 -m unittest discover -s bench/runs"""

import os
import re
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
import agent_pairs_replay as pairs  # noqa: E402
from test_agent_pairs_run import read, run_dir, section  # noqa: E402
from test_agent_prs_19_run import NAMES, load_json, replay_files  # noqa: E402
from test_agent_prs_all_run import base_name, plain  # noqa: E402

RUN = os.path.join(HERE, "20261230T043347Z-agent-conflicts-19-repos")
OLD = run_dir("-agent-prs-19-repos")
TITLE = "conflicted files again, on main 21c0a1b3"


class Rerun(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.replay = load_json(RUN, "replay.json")
        cls.files = {(f["merge"], f["path"]): f for f in cls.replay["files"]}
        old = load_json(OLD, "replay.json")
        cls.old_files = {(f["merge"], f["path"]): f for f in old["files"]}
        cls.removed_then = {t: set(pairs.removals(replay_files(old), t)) for t in pairs.TOOLS}
        cls.removed = {t: {k for k, f in cls.files.items() if t not in f["left"]} for t in pairs.TOOLS}
        # One verdict per removed file and tool: this run's, else the old one on the same bytes.
        verdicts = {(c["tool"], c["merge"], c["path"], c["result_sha256"]): c
                    for d in (OLD, RUN) for c in load_json(d, "checks.json")}
        cls.new_checks = load_json(RUN, "checks.json")
        cls.checks = {}
        for t in pairs.TOOLS:
            found = [verdicts.get((t, *k, cls.files[k]["sha256"][t])) for k in cls.removed[t]]
            cls.checks[t] = [c for c in found if c]
        cls.doc = section(read(ROOT, "docs", "BENCHMARK.md"), TITLE)
        cls.flat = " ".join(cls.doc.split())
        cls.rows = {plain(l) for l in cls.doc.split("\n") if l.startswith("|")}

    def numbers(self, tool):
        """(git conflicts, removed, share, read, false clean, unsure)"""
        git, removed = len(self.files), len(self.removed[tool])
        v = [c["verdict"] for c in self.checks[tool]]
        return git, removed, f"{removed * 1000 // git / 10:g}%", len(v), v.count("false_clean"), v.count("unsure")

    def only(self, a, b):
        """How many files tool `a` removes and tool `b` leaves."""
        return len(self.removed[a] - self.removed[b])

    def test_the_run_has_the_same_files_and_whole_records(self):
        self.assertEqual(len(self.files), len(self.replay["files"]))
        self.assertEqual(set(self.files), set(self.old_files))
        for f in self.files.values():
            self.assertEqual(set(f["sha256"]) | set(f["left"]), set(pairs.TOOLS))
            self.assertEqual(set(f["sha256"]) & set(f["left"]), set())
        repos = len({base_name(f["repo"]) for f in self.files.values()})
        self.assertIn(f"the {len(self.files)} files are in {repos} of them", self.flat)

    def test_every_yonk_result_was_read_and_new_verdicts_are_on_these_bytes(self):
        self.assertEqual(len(self.checks["yonk"]), len(self.removed["yonk"]))
        for c in self.new_checks:
            key = c["merge"], c["path"]
            self.assertIn(key, self.removed[c["tool"]])
            self.assertEqual(c["result_sha256"], self.files[key]["sha256"][c["tool"]], key)
        new = self.removed["yonk"] - self.removed_then["yonk"]
        self.assertEqual({(c["merge"], c["path"]) for c in self.new_checks if c["tool"] == "yonk"}, new)

    def test_the_table_is_the_run(self):
        for tool, name in NAMES.items():
            git, removed, share, n, bad, unsure = self.numbers(tool)
            self.assertIn(f"| Tool | Removed | Of {git} |", self.doc)
            self.assertIn(f"| {name} | {removed} | {share} | {n} | {bad} | {unsure} |", self.rows)
        self.assertIn(self.replay["commit"], self.doc)
        self.assertIn(self.replay["yonk_sha256"][:12], self.doc)
        self.assertIn("**Yonk now removes the most conflicts", self.flat)
        self.assertEqual(max(NAMES, key=lambda t: len(self.removed[t])), "yonk")

    def test_the_prose_counts_are_the_run(self):
        then, now = self.removed_then["yonk"], self.removed["yonk"]
        self.assertIn(f"Yonk went from {len(then)} to {len(now)}: it newly removes {len(now - then)} files and "
                      f"now leaves {len(then - now)}", self.flat)
        for merge, path in then - now:
            self.assertIn(f"`{merge[:12]}`", self.flat)
            self.assertIn(os.path.basename(path), self.flat)
        self.assertEqual(self.removed["mergiraf"], self.removed_then["mergiraf"])
        more = self.removed["weave"] - self.removed_then["weave"]
        self.assertEqual({p.rsplit(".", 1)[1] for _, p in more}, {"mdx"})
        self.assertIn(f"weave removes {len(more)} more, both `.mdx`", self.flat)
        self.assertIn(f"{self.only('mergiraf', 'yonk')} files that Mergiraf removes and {self.only('weave', 'yonk')} "
                      f"that weave removes stay conflicted with Yonk. Yonk removes {self.only('yonk', 'mergiraf')} "
                      f"files that Mergiraf leaves and {self.only('yonk', 'weave')} that weave leaves", self.flat)
        new = sum(c["tool"] == "yonk" for c in self.new_checks)
        self.assertIn(f"{new} newly, against base, ours and theirs, and {len(now) - new} by a verdict", self.flat)
        unread = {t: len(self.removed[t]) - len(self.checks[t]) for t in pairs.TOOLS}
        self.assertIn(f"{unread['weave']} of weave's results and {unread['mergiraf']} of Mergiraf's were not read",
                      self.flat)

    def test_every_bad_or_unsure_result_is_published(self):
        for c in self.checks["yonk"]:
            if c["verdict"] == "right":
                continue
            rows = [l for l in self.doc.split("\n") if l.startswith("|") and c["merge"][:12] in l
                    and f"`{c['path']}`" in l and c["verdict"].replace("_", " ") in l]
            self.assertEqual(len(rows), 1, c)
        # The rivals' are not listed again: they must be the ones the old section lists.
        then = load_json(OLD, "checks.json")
        for t in ("weave", "mergiraf"):
            bad = {(c["merge"], c["path"], c["verdict"]) for c in self.checks[t] if c["verdict"] != "right"}
            self.assertEqual(bad, {(c["merge"], c["path"], c["verdict"]) for c in then
                                   if c["tool"] == t and c["verdict"] != "right"})
        # The old run's wrong Yonk merges are named even though they are gone.
        for c in then:
            if c["tool"] == "yonk" and c["verdict"] == "false_clean":
                self.assertIn(f"`{c['merge'][:12]}`", self.flat)


if __name__ == "__main__":
    unittest.main()
