"""Tests for 20261230T034400Z-dup-defs-replay/: its script on a local repo, and
its saved results against each other."""

import importlib.util
import json
import os
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
RUN = os.path.join(HERE, "20261230T034400Z-dup-defs-replay")
spec = importlib.util.spec_from_file_location("dup_defs_replay", os.path.join(RUN, "replay.py"))
replay = importlib.util.module_from_spec(spec)
spec.loader.exec_module(replay)


def change(status, old, new, path="f", mode="100644"):
    return (status, path, mode, mode, old, new)


class BothChanged(unittest.TestCase):
    def test_table(self):
        M = lambda new: change("M", "o", new)
        cases = [
            ("both edit", M("a"), M("b"), ("f", "o", "a", "b"), None),
            ("add/add", change("A", "0", "a"), change("A", "0", "b"), ("f", None, "a", "b"), None),
            ("same result", M("a"), M("a"), None, "same content on both sides"),
            ("mode only", M("o"), M("b"), None, "content changed on one side only"),
            ("modify/delete", M("a"), change("D", "o", "0"), None, "deleted on a side"),
            ("symlink", change("M", "o", "a", mode="120000"), M("b"), None, "symlink or submodule"),
            ("one side renames", change("R090", "o", "a", path="g"), M("b"), ("g", "o", "a", "b"), None),
            ("two names", change("R090", "o", "a", path="g"), change("R090", "o", "b", path="h"),
             None, "renamed two ways"),
        ]
        for name, ours, theirs, file, why in cases:
            with self.subTest(name):
                got = replay.both_changed({"f": ours}, {"f": theirs})
                self.assertEqual(got, ([file] if file else [], {why: 1} if why else {}))


class Replay(unittest.TestCase):
    def test_a_file_git_merges_cleanly_that_one_binary_refuses(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "src")

            def git(*args):
                return subprocess.run(["git", "-C", src, "-c", "user.name=t", "-c", "user.email=t@t.invalid",
                                       *args], check=True, capture_output=True, text=True).stdout.strip()

            def commit(lines):
                with open(os.path.join(src, "f.py"), "w") as f:
                    f.write("\n".join(lines) + "\n")
                git("add", "f.py")
                git("commit", "-qm", "c")
                return git("rev-parse", "HEAD")

            os.mkdir(src)
            git("init", "-q")
            git("config", "uploadpack.allowFilter", "true")
            git("config", "uploadpack.allowAnySHA1InWant", "true")
            lines = [str(i) for i in range(9)]
            base = commit(lines)
            ours = commit(["a", *lines[1:]])
            git("checkout", "-q", base)
            theirs = commit([*lines[:-1], "b"])
            binaries = []
            for name, code in (("before", 0), ("after", 1)):
                binaries.append(os.path.join(tmp, name))
                with open(binaries[-1], "w") as f:
                    # merge -o OUT BASE OURS THEIRS PATH
                    f.write(f'#!/bin/sh\ncat "$5" > "$3"\nexit {code}\n')
                os.chmod(binaries[-1], 0o755)
            entries = [{"merge": "m", "base": base, "parents": [ours, theirs], "kind": "pair"},
                       {"merge": "n", "base": base, "parents": [ours, "1" * 40], "kind": "pair"}]
            work = os.path.join(tmp, "work")
            got = replay.replay("o/n", entries, work, binaries, 1, url="file://" + src)
            self.assertEqual(got["files"], [{"kind": "pair", "merge": "m", "path": "f.py", "git": "clean",
                                             "before": "clean", "after": "conflict", "same_output": False}])
            self.assertEqual(got["not_replayed"], [{"merge": "n", "missing": ["1" * 40]}])
            self.assertTrue(os.path.isfile(os.path.join(work, "changed", "o-n", "m-0", "after")))


class Saved(unittest.TestCase):
    def test_the_rows_add_up_to_the_summary_and_one_file_changed(self):
        with open(os.path.join(RUN, "files.tsv"), encoding="utf-8") as f:
            head, *rows = [line.rstrip("\n").split("\t") for line in f]
        rows = [dict(zip(head, r)) for r in rows]
        with open(os.path.join(RUN, "summary.json")) as f:
            summary = json.load(f)
        self.assertEqual(summary["failed"], [])
        self.assertEqual(summary["total"]["entries"], sum(map(len, replay.entries(HERE).values())))
        self.assertEqual(summary["total"]["files"], len(rows))
        self.assertEqual(summary["total"]["git_clean"], sum(r["git"] == "clean" for r in rows))
        changed = [(r["repo"], r["merge"][:12], r["path"], r["before"], r["after"])
                   for r in rows if r["before"] != r["after"] or r["same_output"] != "True"]
        self.assertEqual(changed, [("BerriAI/litellm", "906ed3cad5cf", "tests/e2e/proxy_client.py",
                                    "clean", "conflict")])


if __name__ == "__main__":
    unittest.main()
