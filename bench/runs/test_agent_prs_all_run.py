"""The committed rerun over the whole agent-PR corpus is what
docs/BENCHMARK.md, docs/bench/AGENT_PRS.md and docs/COMPARISON.md publish
(bead yonk-ccmsd.13). Offline: python3 -m unittest discover -s bench/runs"""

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
from test_agent_pairs_run import read, section  # noqa: E402

(RUN,) = glob.glob(os.path.join(HERE, "*-agent-prs-all"))
OLD = glob.glob(os.path.join(HERE, "*-agent-prs-pairs"))[0]
CORPUS = os.path.join(RUN, "corpus.toml")
BEAD = "yonk-ccmsd.13"
NAMES = {"yonk": "Yonk", "weave": "weave 0.7.1", "mergiraf": "Mergiraf 0.20.0"}
NUMBER = re.compile(r"(?<![\w.,#-])\d[\d,.]*%?(?![\w-])")


def base_name(repo):
    return repo.removesuffix(pairs.SUFFIX)


def plain(text):
    """A table line without bold marks and thousands separators."""
    return re.sub(r"[*,]", "", text)


def slug(heading):
    return re.sub(r"[^\w\- ]", "", heading.lower()).replace(" ", "-")


def benchmark_numbers(text):
    """The numbers of a block of COMPARISON.md, without links, code and versions."""
    text = re.sub(r"`[^`]*`", "", re.sub(r"\]\([^)]*\)", "", text))
    text = text.replace("0.7.1", "").replace("0.20.0", "")
    return [n.rstrip(".,") for n in NUMBER.findall(re.sub(r"#\d+", "", text))]


def blocks(body):
    """The table cells, bullets and paragraphs of a section."""
    out = []
    for para in re.split(r"\n\s*\n|\n(?=- )", body):
        if para.lstrip().startswith("|"):
            rows = para.strip().split("\n")
            out += [c for r in rows[2:] for c in r.strip().strip("|").split(" | ")]
        else:
            out.append(para)
    return out


class RunTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files = pairs.load_run(RUN)
        cls.checks = json.loads(read(RUN, "checks.json"))
        cls.run_json = json.loads(read(RUN + ".json"))
        cls.bench = read(ROOT, "docs", "BENCHMARK.md")
        cls.doc = section(cls.bench, BEAD)
        cls.losses = section(read(ROOT, "docs", "bench", "AGENT_PRS.md"), BEAD)
        cls.comparison = read(ROOT, "docs", "COMPARISON.md")
        with open(CORPUS, "rb") as f:
            cls.entries = tomllib.load(f)["merge"]

    # The table rebuilds from the run.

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
        totals = self.run_json["totals"]
        self.assertEqual((totals["merges"], totals["skipped"]), (len(self.entries), 0))
        self.assertIn(f"{totals['merges']:,}", self.doc)
        for tool, name in NAMES.items():
            t = self.run_json["tools"]["totals"][tool]
            seconds = sum(json.loads(read(f))["seconds"] for f in glob.glob(os.path.join(RUN, "*.meta.json"))
                          if (re.search(r"@(\w+)\.meta", f) or [0, "yonk"])[1] == tool)
            v = [c["verdict"] for c in self.checks if c["tool"] == tool]
            flagged = pairs.tool_rows(self.files)["all"][tool][4]
            want = (f"| {name} | {t['conflicts_removed']} | {t['conflicts_removed'] * 1000 // t['git_conflicts'] / 10:g}% "
                    f"| {t['conflicts_added']} | {flagged} | {len(v)} | {v.count('false_clean')} | {v.count('unsure')} "
                    f"| {t['driver_errors']} | {seconds:.0f} |")
            rows = [plain(r) for r in re.findall(rf"(?m)^\| {re.escape(name)} \|.*$", self.doc)]
            self.assertIn(want, rows)

    def test_published_change_since_the_last_run(self):
        """Removed then and now, on the repos both runs have whole."""
        old = pairs.load_run(OLD)
        with open(os.path.join(OLD, "corpus.toml"), "rb") as f:
            both = {base_name(m["repo"]) for m in tomllib.load(f)["merge"]} & {base_name(m["repo"]) for m in self.entries}
        then, now = ({k: x for k, x in files.items() if base_name(x["repo"]) in both} for files in (old, self.files))
        conflicts = {k for k, x in now.items() if x["git"]}
        self.assertEqual(conflicts, {k for k, x in then.items() if x["git"]})
        part = self.doc.split("### Since 2026-12-23", 1)[1].split("\n### ")[0]
        self.assertRegex(part, rf"\b{len(both)} of the repos\b")
        self.assertRegex(part, rf"\b{len(conflicts)} files conflicted\b")
        for tool, name in NAMES.items():
            self.assertIn(f"| {name} | {len(pairs.removals(then, tool))} | {len(pairs.removals(now, tool))} |",
                          [plain(line) for line in part.split("\n")])

    def test_published_split_and_losses_are_the_report(self):
        published = {plain(l) for l in (self.doc + self.losses).split("\n")}
        for line in pairs.report(RUN).split("\n"):
            self.assertIn(line, published)

    # All 19 repos.

    def test_every_repo_is_in_or_named_with_a_reason(self):
        with tempfile.TemporaryDirectory() as t:
            whole = pairs.write_corpus(pairs.CORPUS, os.path.join(t, "corpus.toml"))
        ran = {base_name(m["repo"]) for m in self.entries}
        every = {base_name(m["repo"]) for m in whole}
        self.assertEqual(len(every), 19)
        self.assertLessEqual(ran, every)
        for repo in every - ran:
            self.assertRegex(self.doc, rf"(?m)^- {re.escape(repo)}: \w+")
        left_out = {r for r in every if re.search(rf"(?m)^- {re.escape(r)}: ", self.doc)}
        self.assertEqual(left_out, every - ran)
        # Each repo that ran is there whole, as the corpus lists it.
        self.assertEqual(self.entries, [m for m in whole if base_name(m["repo"]) in ran])

    def test_every_tool_ran_on_every_entry(self):
        for repo in {m["repo"] for m in self.entries}:
            want = {m["merge"] for m in self.entries if m["repo"] == repo}
            for sfx in ("", "@weave", "@mergiraf"):
                name = os.path.join(RUN, pairs.slug(repo) + sfx)
                self.assertEqual(json.loads(read(name + ".meta.json"))["status"], "ok", name)
                d = json.loads(read(name + ".bench.json"))
                self.assertEqual(d["summary"]["skipped"], 0, name)
                self.assertEqual({m["commit"] for m in d["merges"]}, want, name)
                if repo.endswith(pairs.SUFFIX):
                    self.assertNotIn("human", d, name)

    # The hand checks.

    def test_every_yonk_removal_and_the_rivals_sample_are_checked(self):
        got = {t: set() for t in pairs.TOOLS}
        for c in self.checks:
            key = (c["merge"], c["path"])
            self.assertIn(c["verdict"], ("right", "false_clean", "unsure"))
            self.assertTrue(c["reason"])
            self.assertRegex(c["result_sha256"], r"^[0-9a-f]{64}$")
            self.assertIn(key, pairs.removals(self.files, c["tool"]))
            self.assertNotIn(key, got[c["tool"]])
            got[c["tool"]].add(key)
        self.assertEqual(got["yonk"], set(pairs.removals(self.files, "yonk")))
        for t in ("weave", "mergiraf"):
            flagged = {k for k, x in pairs.removals(self.files, t).items() if t in x["flagged"]}
            self.assertLessEqual(set(pairs.sample(self.files, t)) | flagged, got[t], t)

    def test_a_reused_verdict_is_the_old_one_on_the_same_bytes(self):
        old = {(c["tool"], c["merge"], c["path"]): c for c in json.loads(read(OLD, "checks.json"))}
        reused = [c for c in self.checks if "reused_from_sha256" in c]
        self.assertTrue(reused)
        for c in reused:
            self.assertEqual(c["reused_from_sha256"], c["result_sha256"])
            self.assertEqual(c["verdict"], old[c["tool"], c["merge"], c["path"]]["verdict"])

    def test_every_bad_or_unsure_result_is_published(self):
        clean = json.loads(read(RUN, "clean-diffs.json"))
        for c in self.checks + clean:
            if c["verdict"] == "right":
                continue
            row = [l for l in self.doc.split("\n") if l.startswith("|") and c["merge"][:12] in l
                   and c["path"] in l and NAMES[c["tool"]] in l and c["verdict"].replace("_", " ") in l]
            self.assertEqual(len(row), 1, c)

    def test_every_other_clean_result_of_yonk_is_checked(self):
        want = set()
        for f in glob.glob(os.path.join(RUN, "*.bench.json")):
            if "@" not in os.path.basename(f):
                want |= {(m["commit"], d["path"]) for m in json.loads(read(f))["merges"] for d in m.get("clean_diffs") or []}
        self.assertEqual({(c["merge"], c["path"]) for c in json.loads(read(RUN, "clean-diffs.json"))}, want)

    # The comparison page.

    def test_every_benchmark_number_links_to_its_section(self):
        for title in ("Benchmark", "Which one should I use?"):
            for block in blocks(section(self.comparison, title).split("\n", 1)[1]):
                if benchmark_numbers(block):
                    self.assertIn("](BENCHMARK.md#", block)

    def test_every_benchmark_link_has_its_heading(self):
        headings, seen = set(), {}
        for h in re.findall(r"(?m)^#+ (.*)$", re.sub(r"(?ms)^```.*?^```", "", self.bench)):
            n = seen[slug(h)] = seen.get(slug(h), -1) + 1
            headings.add(slug(h) + (f"-{n}" if n else ""))
        anchors = set(re.findall(r"BENCHMARK\.md#([^)\s]+)", self.comparison))
        self.assertTrue(anchors)
        self.assertEqual(anchors - headings, set())

    def test_agent_numbers_are_this_run(self):
        anchor = "BENCHMARK.md#" + slug(self.doc.split("\n")[0])
        totals = self.run_json["tools"]["totals"]
        body = section(self.comparison, "Benchmark")
        (row,) = [l for l in body.split("\n") if l.startswith("| Agent PRs")]
        cells = row.strip().strip("|").split(" | ")
        self.assertEqual(len(cells), 5)
        for cell in cells:
            self.assertIn(anchor, cell)
        git = totals["yonk"]["git_conflicts"]
        self.assertIn(f"{self.run_json['totals']['merges']:,}", cells[0])
        self.assertIn(f"{git} conflicted files", cells[1])
        for cell, tool in zip(cells[2:], ("weave", "mergiraf", "yonk")):
            t = totals[tool]
            self.assertIn(f"{t['conflicts_removed']} removed ({t['conflicts_removed'] * 1000 // git / 10:g}%), "
                          f"{t['conflicts_added']} added", cell.replace("*", ""))
        (row,) = [l for l in body.split("\n") if l.startswith("| False clean merges among")]
        for cell, tool in zip(row.strip().strip("|").split(" | ")[2:], ("weave", "mergiraf", "yonk")):
            bad = sum(c["tool"] == tool and c["verdict"] == "false_clean" for c in self.checks)
            self.assertRegex(cell, rf"^\s*\d+ and {bad}\b")
            self.assertIn(anchor, cell)
        # The two old false clean merges stay on the page, as fixed.
        self.assertIn("fixed on main", row)
        self.assertNotIn("#agent-prs-17-repos-305-merges", self.comparison)

    def test_agent_prose_is_this_run(self):
        """The agent-PR bullet and the "Many agents" paragraph, which the table test does not read."""
        totals = self.run_json["tools"]["totals"]
        removed = {t: totals[t]["conflicts_removed"] for t in pairs.TOOLS}
        read_, bad = ({t: sum(c["tool"] == t and want(c) for c in self.checks) for t in pairs.TOOLS}
                      for want in (lambda c: True, lambda c: c["verdict"] == "false_clean"))
        repos = len({base_name(m["repo"]) for m in self.entries})

        def bullet(title, start):
            (b,) = [b for b in re.split(r"\n(?=- )|\n\s*\n", section(self.comparison, title)) if b.startswith(start)]
            return re.sub(r"\s+", " ", b)

        lose = bullet("Benchmark", "- **Agent PRs**")
        self.assertIn(f"Of the {totals['yonk']['git_conflicts']} conflicted files, Mergiraf removes "
                      f"{removed['mergiraf']}, weave {removed['weave']} and Yonk {removed['yonk']} ", lose)
        self.assertIn(f"Mergiraf has {bad['mergiraf']} false clean merges among the {read_['mergiraf']} results read, "
                      f"weave {bad['weave']} among {read_['weave']} and Yonk {bad['yonk']} among {read_['yonk']}", lose)
        self.assertIn(f"The run covers {repos} of the corpus's 19 repos", lose)
        many = bullet("Which one should I use?", "- **Many agents working")
        self.assertIn(f"On {self.run_json['totals']['merges']:,} agent-PR entries, Yonk had {bad['yonk']} among "
                      f"{removed['yonk']} removed conflicts and Mergiraf {bad['mergiraf']} among the "
                      f"{read_['mergiraf']} read", many)
        self.assertIn(f"{removed['mergiraf']} to Yonk's {removed['yonk']} and weave's {removed['weave']}", many)
        (row,) = [l for l in self.comparison.split("\n") if l.startswith("| Agent PRs")]
        self.assertIn(f" of {repos} repos ", row)

    # What to merge next.

    def test_next_shapes_have_a_fixture_and_a_merge_yonk_leaves(self):
        items = re.findall(r"(?ms)^\d+\. .*?(?=^\d+\. |^#|\Z)", self.losses)
        self.assertTrue(1 <= len(items) <= 5, len(items))
        for item in items:
            (fixture,) = set(re.findall(r"fixtures/([\w-]+)", item))
            names = {n.split(".")[0] for n in os.listdir(os.path.join(RUN, "fixtures", fixture))}
            self.assertEqual({"base", "ours", "theirs", "expected"}, names, fixture)
            (merge,) = re.findall(r"merge\s+`([0-9a-f]{12})`", item)
            # A repo this run left out is looked up in the run before it.
            known = {**pairs.load_run(OLD), **self.files}
            self.assertTrue(any(m.startswith(merge) and "yonk" in x["left"] for (m, _), x in known.items()), merge)


if __name__ == "__main__":
    unittest.main()
