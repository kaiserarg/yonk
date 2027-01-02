"""The 2027-01-02 replay of every conflicted file of the agent-PR corpus is what
the newest section of docs/BENCHMARK.md and the agent-PR numbers of
docs/COMPARISON.md and docs/bench/AGENT_PRS.md publish. Only Yonk was run: the
rivals' records are those of the 2026-12-30 run, and a verdict carries over to
the same bytes.
Offline: python3 -m unittest discover -s bench/runs"""

import os
import re
import unittest

import test_agent_conflicts_19_run as dec30
from test_agent_pairs_run import read, section
from test_agent_prs_19_run import load_json
from test_agent_prs_all_run import slug

pairs = dec30.pairs
RUN = os.path.join(dec30.HERE, "20270102T085429Z-agent-conflicts-19-repos")
LAST = dec30.RUN
FIRST = dec30.OLD
RIVALS = ("weave", "mergiraf")


class Beta(dec30.Rerun):
    @classmethod
    def setUpClass(cls):
        cls.replay = load_json(RUN, "replay.json")
        cls.files = {(f["merge"], f["path"]): f for f in cls.replay["files"]}
        last = load_json(LAST, "replay.json")
        cls.old_files = {(f["merge"], f["path"]): f for f in last["files"]}
        cls.removed_then = {t: {k for k, f in cls.old_files.items() if t not in f["left"]} for t in pairs.TOOLS}
        cls.removed = {t: {k for k, f in cls.files.items() if t not in f["left"]} for t in pairs.TOOLS}
        verdicts = {(c["tool"], c["merge"], c["path"], c["result_sha256"]): c
                    for d in (FIRST, LAST, RUN) for c in load_json(d, "checks.json")}
        cls.new_checks = load_json(RUN, "checks.json")
        cls.checks = {}
        for t in pairs.TOOLS:
            found = [verdicts.get((t, *k, cls.files[k]["sha256"][t])) for k in cls.removed[t]]
            cls.checks[t] = [c for c in found if c]
        doc = read(dec30.ROOT, "docs", "BENCHMARK.md")
        cls.doc = section(doc, "conflicted files again, on main " + cls.replay["commit"][:8])
        cls.flat = " ".join(cls.doc.split())
        cls.rows = {dec30.plain(l) for l in cls.doc.split("\n") if l.startswith("|")}
        cls.comparison = read(dec30.ROOT, "docs", "COMPARISON.md")
        cls.anchor = "BENCHMARK.md#" + slug(cls.doc.split("\n")[0])
        # The first such section is the one the site links to: it must be this one.
        titles = re.findall(r"(?m)^## (.*conflicted files again.*)$", doc)
        cls.newest = titles[0] == cls.doc.split("\n")[0]

    def test_the_section_is_the_newest(self):
        self.assertTrue(self.newest)

    def test_the_rivals_records_are_the_saved_ones(self):
        self.assertEqual(self.replay["rivals_reused"]["from"], os.path.basename(LAST))
        for k, f in self.files.items():
            old = self.old_files[k]
            for t in RIVALS:
                self.assertEqual(t in f["left"], t in old["left"], k)
                self.assertEqual(f["sha256"].get(t), old["sha256"].get(t), k)

    def test_every_yonk_result_was_read_and_new_verdicts_are_on_these_bytes(self):
        self.assertEqual(len(self.checks["yonk"]), len(self.removed["yonk"]))
        changed = {k for k in self.removed["yonk"]
                   if self.old_files[k]["sha256"].get("yonk") != self.files[k]["sha256"]["yonk"]}
        self.assertEqual({(c["merge"], c["path"]) for c in self.new_checks}, changed)
        for c in self.new_checks:
            self.assertEqual((c["tool"], c["result_sha256"]),
                             ("yonk", self.files[c["merge"], c["path"]]["sha256"]["yonk"]))

    def test_the_prose_counts_are_the_run(self):
        then, now = self.removed_then["yonk"], self.removed["yonk"]
        self.assertIn(f"Yonk went from {len(then)} to {len(now)}: it newly removes {len(now - then)} files and "
                      f"now leaves {len(then - now)}", self.flat)
        for merge, path in (then - now) | (now - then):
            self.assertIn(f"`{merge[:12]}`", self.flat)
        for _, path in then - now:
            self.assertIn(os.path.basename(path), self.flat)
        self.assertIn(f"The other {len(then & now)} results have the same bytes as then", self.flat)
        self.assertIn(f"{self.only('mergiraf', 'yonk')} files that Mergiraf removes and {self.only('weave', 'yonk')} "
                      f"that weave removes stay conflicted with Yonk. Yonk removes {self.only('yonk', 'mergiraf')} "
                      f"files that Mergiraf leaves and {self.only('yonk', 'weave')} that weave leaves", self.flat)
        new = len(self.new_checks)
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
        # The wrong Yonk merges of the first run are named even though they are gone.
        for c in load_json(FIRST, "checks.json"):
            if c["tool"] == "yonk" and c["verdict"] == "false_clean":
                self.assertIn(f"`{c['merge'][:12]}`", self.flat)

    def test_agent_prs_summary_is_the_run(self):
        y, w, m = (self.numbers(t) for t in ("yonk", "weave", "mergiraf"))
        top = " ".join(read(dec30.ROOT, "docs", "bench", "AGENT_PRS.md").split("\n## ")[0].split())
        self.assertIn(self.anchor, top)
        self.assertIn(f"of the {y[0]} conflicted files, Yonk removes {y[1]} ({y[2]}), Mergiraf {m[1]} ({m[2]}) "
                      f"and weave {w[1]} ({w[2]})", top)
        self.assertIn(f"all {y[3]} of Yonk's, {m[3]} of Mergiraf's and {w[3]} of weave's", top)
        self.assertIn(f"{m[4]} of Mergiraf's and {w[4]} of weave's are false clean merges", top)
        self.assertEqual(y[4], 0)
        self.assertIn(f"None of Yonk's was found to be one in this run, and {y[5]} are unsure", top)
        self.assertIn(f"Mergiraf removes {self.only('mergiraf', 'yonk')} files that Yonk leaves "
                      f"and weave {self.only('weave', 'yonk')}.", top)

    def test_comparison_table_is_the_run(self):
        numbers = {t: self.numbers(t) for t in pairs.TOOLS}
        body = section(self.comparison, "Benchmark")
        (row,) = [l for l in body.split("\n") if l.startswith("| Agent PRs")]
        cells = row.strip().strip("|").split(" | ")
        self.assertIn(" of 19 repos ", cells[0])
        self.assertIn(f"{numbers['yonk'][0]} conflicted files", cells[1])
        order = ("weave", "mergiraf", "yonk")
        for cell in cells:
            self.assertIn(self.anchor, cell)
        for cell, t in zip(cells[2:], order):
            self.assertIn(f"{numbers[t][1]} removed ({numbers[t][2]})", cell)
        (row,) = [l for l in body.split("\n") if l.startswith("| False clean merges among")]
        for cell, t in zip(row.strip().strip("|").split(" | ")[2:], order):
            self.assertRegex(cell, rf"^\s*\d+ and {numbers[t][4]}\b.*\b{numbers[t][3]} agent-PR results read")
            self.assertIn(self.anchor, cell)
        self.assertIn("fixed on main", row)

    def test_comparison_prose_is_the_run(self):
        y, w, m = (self.numbers(t) for t in ("yonk", "weave", "mergiraf"))

        def bullet(title, start):
            (b,) = [b for b in re.split(r"\n(?=- )|\n\s*\n", section(self.comparison, title)) if b.startswith(start)]
            return re.sub(r"\s+", " ", b)

        most = bullet("Benchmark", "- **Agent PRs**")
        self.assertIn(f"Of the {y[0]} conflicted files, Mergiraf removes {m[1]}, weave {w[1]} and Yonk {y[1]}; "
                      f"{self.only('mergiraf', 'yonk')} of Mergiraf's and {self.only('weave', 'yonk')} of weave's "
                      "stay conflicted with Yonk", most)
        self.assertIn(f"Mergiraf has {m[4]} false clean merges among the {m[3]} results read, "
                      f"weave {w[4]} among {w[3]} and Yonk {y[4]} among {y[3]}", most)
        many = bullet("Which one should I use?", "- **Many agents working")
        self.assertIn(f"On the agent PRs of 19 repos, Yonk had {y[4]} among {y[1]} removed conflicts, all read "
                      f"({y[5]} unsure), weave {w[4]} among the {w[3]} read and Mergiraf {m[4]} among the {m[3]} read",
                      many)
        self.assertIn(f"{y[1]} to Mergiraf's {m[1]} and weave's {w[1]}", many)


if __name__ == "__main__":
    unittest.main()
