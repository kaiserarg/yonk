"""agent_conflicts_replay.py on a small local repo, with shell scripts as the
tools. No network: python3 -m unittest discover -s bench/runs"""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import agent_conflicts_replay as conflicts  # noqa: E402


def git(repo, *args):
    who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"]
    return subprocess.run(["git", "-C", repo, *who, *args], check=True, capture_output=True, text=True).stdout.strip()


class Replay(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.work, self.repo = t.name, os.path.join(t.name, "repo")
        os.mkdir(self.repo)
        git(self.repo, "init", "-q", "-b", "main")
        self.base = self.commit({"a.py": "x = 1\n", "b.py": "y = 1\n"})
        self.ours = self.commit({"a.py": "x = 2\n", "b.py": "y = 1\n"})
        git(self.repo, "checkout", "-q", self.base)
        self.theirs = self.commit({"a.py": "x = 3\n", "b.py": "y = 2\n"})

    def commit(self, files):
        for name, text in files.items():
            with open(os.path.join(self.repo, name), "w") as f:
                f.write(text)
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-q", "-m", "c")
        return git(self.repo, "rev-parse", "HEAD")

    def entry(self, theirs):
        return {"repo": "o/r+pairs", "merge": "f" * 40, "parents": [self.ours, theirs], "base": self.base}

    def test_only_the_files_git_leaves_are_listed(self):
        self.assertEqual(conflicts.conflicted(self.repo, self.entry(self.theirs)), ["a.py"])
        self.assertEqual(conflicts.conflicted(self.repo, self.entry(self.base)), [])

    def test_each_tool_gets_its_own_record(self):
        setup = os.path.join(self.work, "yonk")  # stands in for `yonk setup`
        with open(setup, "w") as f:
            f.write("#!/bin/sh\necho '*.py merge=yonk' >>.gitattributes\n")
        os.chmod(setup, 0o755)
        drivers = {"yonk": "echo 'x = 5' >%A", "weave": "exit 1; :"}
        (got,) = conflicts.replay(self.repo, self.work, self.entry(self.theirs), drivers, setup)
        self.assertEqual((got["path"], got["left"]), ("a.py", ["weave"]))
        self.assertEqual(got["sha256"], {"yonk": hashlib.sha256(b"x = 5\n").hexdigest()})
        self.assertEqual(conflicts.replay(self.repo, self.work, self.entry(self.base), drivers, setup), [])


class Verdicts(unittest.TestCase):
    def test_every_unread_result_has_a_verdict_on_the_same_bytes(self):
        run = os.path.join(HERE, "20261230T043347Z-agent-conflicts-19-repos")
        with open(os.path.join(run, "unread.json")) as f:
            unread = json.load(f)
        with open(os.path.join(run, "checks.json")) as f:
            checks = json.load(f)
        key = lambda x: (x["repo"], x["merge"], x["path"], x["result_sha256"])
        self.assertEqual([key(c) for c in checks], [key(u) for u in unread])
        for c in checks:
            self.assertIn(c["verdict"], ("right", "wrong", "unsure"))
            self.assertTrue(c["reason"])


if __name__ == "__main__":
    unittest.main()
