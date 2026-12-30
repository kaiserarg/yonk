"""The full bench of the first four repos the 19-repo run did not get to (bead
yonk-dx4j1.2): every repo here is whole, and every finding is in README.md.
Offline: python3 bench/runs/agent-prs-19-full-a/test_run.py"""

import contextlib
import io
import json
import os
import re
import sys
import tempfile
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
RUNS = os.path.dirname(HERE)
sys.path[:0] = [RUNS, os.path.dirname(RUNS)]
import agent_pairs_replay as pairs  # noqa: E402
import aggregate  # noqa: E402
from test_agent_pairs_run import as_recorded, left_out, read, run_dir, section  # noqa: E402

REPOS = ["calcom/cal.com", "airbytehq/airbyte", "temporalio/temporal", "microsoft/typescript-go"]
# Files git leaves conflicted in the pairs of each repo, by the corpus.
PAIR_CONFLICTS = dict(zip(REPOS, (51, 60, 56, 21)))
COMMIT = "961aa46d3f64d098d5ff956f8b651c2f39d0d884"
SUFFIXES = {"yonk": "", "weave": "@weave", "mergiraf": "@mergiraf"}


def base_name(repo):
    return repo.removesuffix(pairs.SUFFIX)


def load_json(*path):
    return json.loads(read(*path))


class FullRunA(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.toml = read(HERE, "corpus.toml")
        cls.entries = tomllib.loads(cls.toml)["merge"]
        cls.finished = {base_name(m["repo"]) for m in cls.entries}
        cls.halves = {}
        for m in cls.entries:
            cls.halves.setdefault(m["repo"], []).append(m)
        cls.docs = {(half, tool): load_json(HERE, pairs.slug(half) + sfx + ".bench.json")
                    for half in cls.halves for tool, sfx in SUFFIXES.items()}
        cls.files = pairs.load_run(HERE)
        cls.readme = read(HERE, "README.md")

    def assert_explained(self, title, merge, path, tool):
        """One line of the README section names the merge, the file and the tool."""
        lines = [l for l in section(self.readme, title).split("\n")
                 if merge[:12] in l and f"`{path}`" in l and tool in l.lower()]
        self.assertEqual(len(lines), 1, (title, merge[:12], path, tool))

    def test_each_finished_repo_has_all_three_tools(self):
        want = set()
        for (half, tool), doc in self.docs.items():
            stem = pairs.slug(half) + SUFFIXES[tool]
            want |= {stem + ".bench.json", stem + ".meta.json"}
            self.assertEqual(load_json(HERE, stem + ".meta.json")["status"], "ok", stem)
            self.assertEqual(doc["summary"]["skipped"], 0, stem)
            ids = [m["commit"] for m in doc["merges"]]
            self.assertEqual(sorted(ids), sorted(m["merge"] for m in self.halves[half]), stem)
            if half.endswith(pairs.SUFFIX):
                self.assertNotIn("human", doc, stem)
        got = {f for f in os.listdir(HERE) if f.endswith((".bench.json", ".meta.json"))}
        self.assertEqual(got, want)

    def test_no_repo_is_partly_there(self):
        with tempfile.TemporaryDirectory() as t:
            whole = pairs.write_corpus(pairs.CORPUS, os.path.join(t, "corpus.toml"), only=sorted(self.finished))
        self.assertEqual(self.entries, whole)
        missing = left_out(self.toml)
        self.assertEqual(missing | self.finished, set(REPOS))
        self.assertEqual(missing & self.finished, set())
        for repo in missing:
            self.assertRegex(section(self.readme, "Repos"), rf"(?m)^- {re.escape(repo)}: \w+")

    def test_the_git_conflicts_are_those_of_the_corpus(self):
        count = {}
        for (merge, _), x in self.files.items():
            count[merge] = count.get(merge, 0) + x["git"]
        total = dict.fromkeys(self.finished, 0)
        for m in self.entries:
            if "git_conflicts" in m:
                self.assertEqual(count.get(m["merge"], 0), m["git_conflicts"], m["merge"])
                total[base_name(m["repo"])] += m["git_conflicts"]
        self.assertEqual(total, {r: PAIR_CONFLICTS[r] for r in self.finished})

    def test_every_finding_is_explained(self):
        for (merge, path), x in self.files.items():
            for tool in x["left"] if not x["git"] else ():
                if tool not in x["caught"]:
                    self.assert_explained("Added conflicts", merge, path, tool)
            for tool in x["caught"]:
                self.assert_explained("Caught breaks", merge, path, tool)
            for tool in x["flagged"] - x["left"] if x["git"] else ():
                self.assert_explained("Clean merges", merge, path, tool)
        errors = 0
        for (_, tool), doc in self.docs.items():
            if tool == "yonk":
                continue
            self.assertEqual(doc["summary"]["driver_errors"], len(doc["driver_errors"]))
            for e in doc["driver_errors"]:
                errors += 1
                self.assert_explained("Driver errors", e["commit"], e["path"], tool)
        self.assertRegex(section(self.readme, "Driver errors"), rf"(?m)^{errors} driver errors?\b")

    def test_the_left_files_are_those_of_the_19_repo_replay(self):
        replay = {(f["merge"], f["path"]): set(f["left"])
                  for f in load_json(run_dir("-agent-prs-19-repos"), "replay.json")["files"]
                  if base_name(f["repo"]) in self.finished}
        mine = {k: x["left"] for k, x in self.files.items() if x["git"]}
        self.assertEqual(set(mine), set(replay))
        for (merge, path), left in mine.items():
            for tool in left ^ replay[merge, path]:
                self.assertNotEqual(tool, "yonk", "the same build must leave the same files")
                self.assert_explained("Against the 19-repo replay", merge, path, tool)

    def test_the_build_is_named(self):
        build = load_json(HERE, "build.json")
        self.assertEqual(build["yonk"]["commit"], COMMIT)
        self.assertRegex(build["yonk"]["sha256"], r"^[0-9a-f]{64}$")
        self.assertIn(COMMIT, self.readme)
        versions = {t["name"]: (t["status"], t["version"]) for t in load_json(HERE, "tools.json")}
        self.assertEqual(versions, {"git": ("ok", build["git"]), "yonk": ("ok", build["yonk"]["version"]),
                                    "weave": ("ok", "weave-driver 0.7.1"), "mergiraf": ("ok", "mergiraf 0.20.0")})

    def test_the_tables_are_the_run(self):
        table = pairs.report(HERE).split("\n\n")[0]
        self.assertIn(table, self.readme)
        with tempfile.TemporaryDirectory() as t:
            out = os.path.join(t, "out.json")
            with contextlib.redirect_stdout(io.StringIO()):
                aggregate.main(["combine", os.path.join(HERE, "corpus.toml"), HERE, out, os.path.join(t, "out.md"),
                                "--tools", "git,yonk,weave,mergiraf"])
            got, want = load_json(out), load_json(HERE, "combined.json")
        for d in (got, want):
            d.pop("generated_at")
            d.pop("notes", None)
        as_recorded(got, want)
        self.assertEqual(got, want)


if __name__ == "__main__":
    unittest.main()
