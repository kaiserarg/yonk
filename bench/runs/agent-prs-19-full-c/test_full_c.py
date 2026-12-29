"""The full bench of four big repos of the agent-PR corpus, on the Yonk build
of the 19-repo run (bead yonk-dx4j1.4): a repo is here whole or named in
left-out.json with the reason, and notes.json explains every added conflict,
caught break, driver error and difference from that run's replay.json.
Offline: python3 -m unittest bench/runs/agent-prs-19-full-c/test_full_c.py"""

import json
import os
import re
import sys
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
RUNS = os.path.dirname(HERE)
sys.path.insert(0, RUNS)
import agent_pairs_replay as pairs  # noqa: E402

REPOS = {"grafana/grafana", "getsentry/sentry", "microsoft/vscode", "BerriAI/litellm"}
REPLAY = os.path.join(RUNS, "20261225T164533Z-agent-prs-19-repos", "replay.json")
COMMIT = "961aa46d3f64d098d5ff956f8b651c2f39d0d884"
SFX = {"yonk": "", "weave": "@weave", "mergiraf": "@mergiraf"}
NOT_RESULTS = {"build.json", "tools.json", "notes.json", "left-out.json"}


def load(*path):
    with open(os.path.join(*path), encoding="utf-8") as f:
        return json.load(f)


def toml(path):
    with open(path, "rb") as f:
        return tomllib.load(f)


def result_files(repo):
    """The 12 files of a finished repo."""
    return {pairs.slug(r) + s + kind for r in (repo, repo + pairs.SUFFIX)
            for s in SFX.values() for kind in (".bench.json", ".meta.json")}


def needed_notes(benches, replay):
    """{(repo, merge, path, tool, kind)} that notes.json has to explain.
    `benches` is {(repo, tool): bench document}, `replay` {(merge, path): tools
    that left the file}."""
    want = set()
    for (repo, tool), doc in benches.items():
        for m in doc["merges"]:
            git, left = set(m["git_conflicted_files"]), set(m["yonk_conflicted_files"])
            caught = set(m.get("caught_break_files") or [])
            want |= {(repo, m["commit"], p, tool, "added") for p in left - git - caught}
            want |= {(repo, m["commit"], p, tool, "caught_break") for p in caught}
            for p in git:
                if (p in left) != (tool in replay[m["commit"], p]):
                    # Only Mergiraf has a time limit; for Yonk or weave this is a real difference.
                    kind = "time_limit" if tool == "mergiraf" and p in left else "replay_differs"
                    want.add((repo, m["commit"], p, tool, kind))
        want |= {(repo, e["commit"], e["path"], tool, "driver_error") for e in doc.get("driver_errors") or []}
    return want


class FullBenchC(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.entries = toml(os.path.join(HERE, "corpus.toml")).get("merge", [])
        cls.finished = {m["repo"].removesuffix(pairs.SUFFIX) for m in cls.entries}
        cls.left_out = load(HERE, "left-out.json")
        cls.files = set(os.listdir(HERE))
        cls.benches = {(r, t): load(HERE, pairs.slug(r) + s + ".bench.json")
                       for repo in cls.finished for r in (repo, repo + pairs.SUFFIX) for t, s in SFX.items()}
        cls.replay = {(f["merge"], f["path"]): set(f["left"]) for f in load(REPLAY)["files"]}

    def test_every_repo_is_finished_or_left_out_with_a_reason(self):
        self.assertEqual(self.finished | set(self.left_out), REPOS)
        self.assertEqual(self.finished & set(self.left_out), set())
        for repo, reason in self.left_out.items():
            self.assertTrue(reason.strip(), repo)

    def test_only_finished_repos_have_files(self):
        want = set().union(*(result_files(r) for r in self.finished))
        self.assertEqual({f for f in self.files if f.endswith(".json")} - NOT_RESULTS, want)

    def test_each_finished_repo_has_every_entry_for_all_three_tools(self):
        doc = toml(pairs.CORPUS)
        whole = doc["merge"] + [pairs.pair_entry(p) for p in doc["pair"]]
        names = {n for r in self.finished for n in (r, r + pairs.SUFFIX)}
        self.assertEqual(self.entries, [m for m in whole if m["repo"] in names])
        for (repo, tool), d in self.benches.items():
            with self.subTest(repo=repo, tool=tool):
                want = sorted(m["merge"] for m in whole if m["repo"] == repo)
                self.assertEqual(sorted(m["commit"] for m in d["merges"]), want)
                self.assertEqual(d["summary"]["merges"], len(want))
                self.assertEqual(d["summary"]["skipped"], 0)
                meta = load(HERE, pairs.slug(repo) + SFX[tool] + ".meta.json")
                self.assertEqual((meta["status"], meta["error"], meta["tool"]), ("ok", None, tool))

    def test_git_leaves_the_files_of_the_replay_conflicted(self):
        """Also what makes the rows safe to combine: git and all tools saw the same merges."""
        for (repo, tool), d in self.benches.items():
            got = {(m["commit"], p) for m in d["merges"] for p in m["git_conflicted_files"]}
            commits = {m["commit"] for m in d["merges"]}
            self.assertEqual(got, {k for k in self.replay if k[0] in commits}, (repo, tool))

    def test_no_pair_is_compared_with_a_human(self):
        for (repo, tool), d in self.benches.items():
            if repo.endswith(pairs.SUFFIX):
                self.assertNotIn("human", d, (repo, tool))
                self.assertTrue(all(m["yonk_matches_human"] is None for m in d["merges"]), (repo, tool))

    def test_the_build_and_the_rival_versions(self):
        build = load(HERE, "build.json")
        self.assertEqual(build["yonk"]["commit"], COMMIT)
        self.assertRegex(build["yonk"]["sha256"], r"^[0-9a-f]{64}$")
        tools = {t["name"]: t for t in load(HERE, "tools.json")}
        self.assertEqual({t["status"] for t in tools.values()}, {"ok"})
        self.assertTrue(re.search(r"\b0\.7\.1\b", tools["weave"]["version"]))
        self.assertTrue(re.search(r"\b0\.20\.0\b", tools["mergiraf"]["version"]))

    def test_the_notes_explain_every_finding_and_nothing_else(self):
        notes = load(HERE, "notes.json")
        keys = [(n["repo"], n["merge"], n["path"], n["tool"], n["kind"]) for n in notes]
        self.assertEqual(len(keys), len(set(keys)))
        self.assertEqual(set(keys), needed_notes(self.benches, self.replay))
        for n in notes:
            self.assertTrue(n["reason"].strip(), n)

    def test_needed_notes_finds_each_kind(self):
        def doc(git, left, caught=(), errors=()):
            return {"merges": [{"commit": "c", "git_conflicted_files": git, "yonk_conflicted_files": left,
                                "caught_break_files": list(caught)}],
                    "driver_errors": [{"commit": "c", "path": p, "kind": "timeout"} for p in errors]}
        replay = {("c", "a"): {"yonk"}}
        cases = [
            ("yonk", doc(["a"], ["a"]), set()),
            ("yonk", doc(["a"], []), {("a", "replay_differs")}),
            ("weave", doc(["a"], ["a"]), {("a", "replay_differs")}),
            ("mergiraf", doc(["a"], ["a"], errors=["a"]), {("a", "time_limit"), ("a", "driver_error")}),
            ("yonk", doc(["a"], ["a", "b", "d"], caught=["d"]), {("b", "added"), ("d", "caught_break")}),
        ]
        for tool, d, want in cases:
            got = needed_notes({("r", tool): d}, replay)
            self.assertEqual({(k[2], k[4]) for k in got}, want, (tool, d))


if __name__ == "__main__":
    unittest.main()
