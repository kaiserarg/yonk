"""Offline tests for agent_prs_replay.py: python3 -m unittest discover -s bench/runs"""

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import agent_prs_replay  # noqa: E402

ENV = {**agent_prs_replay.ENV, "GIT_CONFIG_NOSYSTEM": "1", "HOME": "/nonexistent"}


def git(repo, *args):
    p = subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, env={**os.environ, **ENV})
    if p.returncode != 0:
        raise AssertionError(f"git {args}: {p.stderr}")
    return p.stdout.strip()


def commit(repo, files, msg, parents=()):
    for name, text in files.items():
        with open(os.path.join(repo, name), "w") as f:
            f.write(text)
    git(repo, "add", "-A")
    tree = git(repo, "write-tree")
    args = ["commit-tree", tree, "-m", msg]
    for p in parents:
        args += ["-p", p]
    return git(repo, *args)


class ReplayTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        t = self.tmp.name
        # The "remote": owner/repo under t/remote, served over file:// so
        # --depth works and any sha can be fetched.
        self.remote = os.path.join(t, "remote", "owner", "repo")
        os.makedirs(self.remote)
        git(self.remote, "init", "--quiet")
        git(self.remote, "config", "uploadpack.allowAnySHA1InWant", "true")
        base = commit(self.remote, {"a.py": "def f():\n    return 1\n"}, "base")
        ours = commit(self.remote, {"a.py": "def f():\n    return 1\n\n\ndef g():\n    return 2\n"}, "ours", [base])
        theirs = commit(self.remote, {"b.py": "x = 1\n"}, "theirs", [base])
        merge = commit(
            self.remote,
            {"a.py": "def f():\n    return 1\n\n\ndef g():\n    return 2\n", "b.py": "x = 1\n"},
            "merge",
            [ours, theirs],
        )
        git(self.remote, "update-ref", "refs/heads/main", merge)
        self.shas = dict(base=base, ours=ours, theirs=theirs, merge=merge)
        entry = (
            '[[merge]]\nrepo = "owner/repo"\nlang = "python"\nagent = "codex"\nkind = "merge"\npr = {pr}\n'
            'merge = "{merge}"\nparents = ["{ours}", "{theirs}"]\nbase = "{base}"\nsignal = "x"\n\n'
        )
        self.corpus = os.path.join(t, "corpus.toml")
        with open(self.corpus, "w") as f:
            f.write(entry.format(pr=1, **self.shas))
            f.write(entry.format(pr=2, **self.shas))
            f.write(entry.format(pr=3, **{**self.shas, "merge": "0" * 40}))
        self.url = "file://" + os.path.join(t, "remote") + "/{repo}"

    def build(self, cache):
        rc = agent_prs_replay.main(["--cache", cache, "--corpus", self.corpus, "--url", self.url])
        self.assertEqual(rc, 0)
        with open(os.path.join(cache, "agent-prs.repos.toml"), "rb") as f:
            return tomllib.load(f)["repo"]

    def test_restacked_summary(self):
        # The target squashed the parent and the child edited its line.
        base = self.shas["theirs"]
        tip = commit(self.remote, {"a.py": "parent\n"}, "parent", [base])
        target = commit(self.remote, {"b.py": "target\n"}, "squash", [base])
        child = commit(self.remote, {"a.py": "child\n", "b.py": "child\n"}, "child", [tip])
        git(self.remote, "update-ref", "refs/heads/child", child)
        with open(self.corpus, "a") as f:
            f.write(
                '[[merge]]\nrepo = "owner/repo"\nlang = "python"\nagent = "codex"\n'
                f'kind = "squash"\npr = 4\nmerge = "{child}"\n'
                f'parents = ["{target}", "{child}"]\nbase = "{base}"\n'
            )
        driver = os.path.join(self.tmp.name, "stub yonk")
        with open(driver, "w") as f:
            f.write('#!/bin/sh\necho "$1 $7" >> "$0.log"\ntest "$7" = b.py\n')
        os.chmod(driver, 0o755)
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            agent_prs_replay.main(["--cache", os.path.join(self.tmp.name, "comparison"),
                                   "--corpus", self.corpus, "--url", self.url, "--yonk", driver])
        self.assertEqual(output.getvalue().splitlines(), [
            "case\trecorded\trestacked",
            "owner/repo#1\t0\t-",
            "owner/repo#2\t0\t-",
            "owner/repo#4\t1\t0",
        ])
        with open(driver + ".log") as f:
            self.assertCountEqual(f.read().splitlines(), ["merge a.py", "merge b.py", "merge b.py"])

    def test_synthetic_history_replays_every_entry(self):
        cache = os.path.join(self.tmp.name, "c1")
        repos = self.build(cache)
        self.assertEqual(len(repos), 1)
        r = repos[0]
        self.assertEqual((r["name"], r["language"], r["max_merges"]), ("owner/repo", "python", 2))
        lines = git(r["url"], "rev-list", "--merges", "--parents", r["commit"]).splitlines()
        self.assertEqual(len(lines), 2)
        for line in lines:
            s, o, t = line.split()
            # The merge result is the recorded merge tree, each side its parent's tree.
            self.assertEqual(git(r["url"], "rev-parse", s + "^{tree}"), git(r["url"], "rev-parse", self.shas["merge"] + "^{tree}"))
            self.assertEqual(git(r["url"], "rev-parse", o + "^{tree}"), git(r["url"], "rev-parse", self.shas["ours"] + "^{tree}"))
            self.assertEqual(git(r["url"], "rev-parse", t + "^{tree}"), git(r["url"], "rev-parse", self.shas["theirs"] + "^{tree}"))
            # And merge-base(O, T) carries exactly the corpus base tree.
            mb = git(r["url"], "merge-base", "--all", o, t).split()
            self.assertEqual(len(mb), 1)
            self.assertEqual(git(r["url"], "rev-parse", mb[0] + "^{tree}"), git(r["url"], "rev-parse", self.shas["base"] + "^{tree}"))

    def test_unfetchable_entry_is_dropped_and_listed(self):
        cache = os.path.join(self.tmp.name, "c2")
        self.build(cache)
        with open(os.path.join(cache, "agent-prs.dropped.json")) as f:
            dropped = json.load(f)
        self.assertEqual([d["pr"] for d in dropped], [3])

    def test_excluded_entry_is_left_out_and_listed(self):
        cache = os.path.join(self.tmp.name, "c6")
        rc = agent_prs_replay.main(
            ["--cache", cache, "--corpus", self.corpus, "--url", self.url, "--exclude", "owner/repo#1"]
        )
        self.assertEqual(rc, 0)
        with open(os.path.join(cache, "agent-prs.repos.toml"), "rb") as f:
            self.assertEqual(tomllib.load(f)["repo"][0]["max_merges"], 1)
        with open(os.path.join(cache, "agent-prs.dropped.json")) as f:
            self.assertEqual(sorted(d["pr"] for d in json.load(f)), [1, 3])

    def test_synthetic_shas_are_reproducible(self):
        a = self.build(os.path.join(self.tmp.name, "c3"))[0]["commit"]
        b = self.build(os.path.join(self.tmp.name, "c4"))[0]["commit"]
        self.assertEqual(a, b)

    def test_rerun_is_offline(self):
        cache = os.path.join(self.tmp.name, "c5")
        first = self.build(cache)[0]["commit"]
        # With the commits in the cache, the remote is not needed again.
        self.url = "file:///nonexistent/{repo}"
        self.assertEqual(self.build(cache)[0]["commit"], first)


if __name__ == "__main__":
    unittest.main()
