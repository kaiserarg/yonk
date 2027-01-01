"""Tests of replay.py: the choice of merges and files, the counting, and that the
saved results, verdicts and summary agree. The replay itself runs where a built
yonk is there (YONK_BIN, or target/release/yonk)."""

import contextlib
import io
import os
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import replay as R  # noqa: E402

BIN = os.environ.get("YONK_BIN") or os.path.join(R.ROOT, "target", "release", "yonk")


class Repo:
    def __init__(self, path):
        self.path = path
        R.git(path, "init", "--quiet", "-b", "main")

    def commit(self, **files):
        for name, text in files.items():
            with open(os.path.join(self.path, name.replace("_", ".")), "w") as f:
                f.write(text)
        R.git(self.path, "add", "-A")
        R.git(self.path, "-c", "user.name=t", "-c", "user.email=t@localhost", "commit", "--quiet",
              "--allow-empty", "-m", "c")
        return R.out(self.path, "rev-parse", "HEAD")

    def merge(self, branch):
        R.git(self.path, "-c", "user.name=t", "-c", "user.email=t@localhost", "merge", "--quiet",
              "--no-ff", "--no-edit", branch)
        return R.out(self.path, "rev-parse", "HEAD")


def history(path):
    """One merge git makes clean that drops an import the other side began to use,
    then the repair."""
    repo = Repo(path)
    body = "".join(f"\n\ndef f{i}():\n    return {i}\n" for i in range(6))
    repo.commit(a_py="import os\nimport sys\n" + body, b_txt="1\n")
    R.git(path, "branch", "side")
    repo.commit(a_py="import os\n" + body, other_txt="x\n")
    R.git(path, "checkout", "--quiet", "side")
    repo.commit(a_py="import os\nimport sys\n" + body + "\n\ndef g():\n    return sys.path\n")
    R.git(path, "checkout", "--quiet", "main")
    merge = repo.merge("side")
    with open(os.path.join(path, "a.py")) as f:
        broken = f.read()
    repair = repo.commit(a_py="import sys\n" + broken)
    return merge, repair


class Choice(unittest.TestCase):
    def test_only_files_both_sides_changed(self):
        with tempfile.TemporaryDirectory() as path:
            merge, repair = history(path)
            found, counts = R.candidates(path, repair, 10)
            self.assertEqual([(m["merge"], m["files"]) for m in found], [(merge, ["a.py"])])
            self.assertEqual(counts["merges_seen"], 1)
            self.assertEqual([c[0] for c in R.next_commits(path, repair, merge, "a.py")], [repair])
            self.assertEqual(R.candidates(path, repair, 0)[0], [])

    def test_rows(self):
        cases = [
            ((True, True, "a", "a", "a"), [True, True, True, True, True]),
            ((True, False, "a", "b", "a"), [True, False, None, True, None]),
            ((False, True, "a", "b", "b"), [False, True, None, None, True]),
        ]
        for args, want in cases:
            self.assertEqual(R.file_row("f", *args), ["f", *want])
        self.assertEqual(R.refused([["x", True, False], ["y", False, False], ["z", True, True]]), ["x"])

    def test_judged_sample_is_fixed_and_bounded(self):
        docs = [{"repo": "r", "refused": [{"merge": str(i), "file": "f"} for i in range(100)]}]
        self.assertEqual(len(R.to_judge(docs, 60, "s")), 60)
        self.assertEqual(R.to_judge(docs, 60, "s"), R.to_judge(docs, 60, "s"))
        self.assertEqual(len(R.to_judge(docs, 200, "s")), 100)

    def test_a_verdict_needs_its_reason_and_repair(self):
        entry = '[[verdict]]\nrepo = "r"\nmerge = "m"\nfile = "f"\n'
        for bad in ('kind = "git_broke"\nwhy = "x"\n', 'kind = "unsure"\nwhy = " "\n', 'kind = "no"\nwhy = "x"\n',
                    'kind = "unsure"\nwhy = "x"\n' + entry + 'kind = "unsure"\nwhy = "x"\n'):
            with tempfile.NamedTemporaryFile("w", suffix=".toml") as f:
                f.write(entry + bad)
                f.flush()
                with self.assertRaises(ValueError, msg=bad):
                    R.load_verdicts(f.name)


class Saved(unittest.TestCase):
    def test_summary_is_the_count_of_results_and_verdicts(self):
        config = R.load_config()
        with open(R.SUMMARY) as f:
            saved = R.json.load(f)
        self.assertEqual(R.summarize(config, R.load_results(config), R.load_verdicts()), saved)
        self.assertEqual(saved["total"]["to_judge_missing"], 0)

    def test_documents_hold_the_table(self):
        with open(R.SUMMARY) as f:
            table = R.table(R.json.load(f))
        for path in (os.path.join(R.HERE, "README.md"), os.path.join(R.ROOT, "docs", "BENCHMARK.md")):
            with open(path) as f:
                self.assertIn(table, f.read(), path)


@unittest.skipUnless(os.path.isfile(BIN), "no built yonk")
class Replay(unittest.TestCase):
    def test_a_dropped_import_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = os.path.join(tmp, "source")
            os.mkdir(source)
            merge, repair = history(source)
            repo = {"name": "t/t", "lang": "Python", "head": repair}
            with contextlib.redirect_stderr(io.StringIO()):
                counts = R.run_repo(repo, 10, os.path.abspath(BIN), os.path.join(tmp, "cache"),
                                    url=source, results=os.path.join(tmp, "results"))
            self.assertEqual((counts["replayed"], counts["failed"]), (1, 0))
            with open(os.path.join(tmp, "results", "t-t.json")) as f:
                doc = R.json.load(f)
            self.assertEqual(doc["merges"][0]["files"], [["a.py", True, False, None, True, None]])
            self.assertEqual([(r["merge"], r["next"][0][0]) for r in doc["refused"]], [(merge, repair)])


if __name__ == "__main__":
    unittest.main()
