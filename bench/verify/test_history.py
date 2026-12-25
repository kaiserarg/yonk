"""Offline tests of history.py and of the committed table.

    python3 -m unittest discover -s bench/verify -p 'test_history.py'
"""

import contextlib
import hashlib
import io
import json
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import history  # noqa: E402

OUT = history.OUTSIDE


def commit(sha="c", share=(1, 2), mode="selected", reason=None, error=None):
    sel, total = share if share else (None, None)
    return {
        "commit": sha,
        "base": sha,
        "mode": None if error else mode,
        "reason": reason,
        "selected": sel,
        "total_tests": total,
        "share": sel / total if total else None,
        "error": error,
    }


def document(commits):
    """A yonk document whose summary agrees with its commits."""
    shares = sorted(c["share"] for c in commits if c["share"] is not None)
    n = len(shares)
    modes = [c["mode"] for c in commits]
    return {
        "commits": commits,
        "summary": {
            "found": len(commits),
            "replayed": sum(c["error"] is None for c in commits),
            "median_share": (shares[n // 2] + shares[(n - 1) // 2]) / 2 if n else None,
            "mean_share": sum(shares) / n if n else None,
            "full_runs": modes.count("full"),
            "none_runs": modes.count("none"),
            "selected_runs": modes.count("selected"),
        },
    }


class Committed(unittest.TestCase):
    """The files in this folder."""

    def setUp(self):
        self.cfg, self.sha = history.load_config(history.CONFIG)

    def test_repo_list(self):
        repos = self.cfg["repo"]
        self.assertEqual(self.cfg["commits"], 50)
        self.assertEqual(len({r["name"] for r in repos}), 10)
        self.assertEqual({r["lang"] for r in repos}, {"ts", "python", "go"})
        for r in repos:
            self.assertRegex(r["head"], r"^[0-9a-f]{40}$")
            self.assertIn(r["licence"], ("MIT", "Apache-2.0"))
        frozen = history.ROOT / "bench/main-breaks/repos.toml"
        self.assertEqual(repos, tomllib.loads(frozen.read_text())["repo"])

    def test_table_is_what_the_json_gives(self):
        self.assertEqual(history.main(["--check"]), 0)

    def test_a_changed_share_makes_the_table_stale(self):
        with tempfile.TemporaryDirectory() as d:
            data = Path(d) / "history"
            shutil.copytree(history.DATA, data)
            for file in sorted(data.glob("*.json")):
                saved = json.loads(file.read_text())
                if "result" in saved:
                    break
            for c in saved["result"]["commits"]:
                c.update(share=1.0, selected=c["total_tests"])
            file.write_text(json.dumps(saved))
            # The document now contradicts its own summary.
            with self.assertRaises(history.BadData):
                history.main(["--check", "--data", str(data)])
            saved["result"]["summary"].update(median_share=1.0, mean_share=1.0)
            file.write_text(json.dumps(saved))
            with contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(history.main(["--check", "--data", str(data)]), 1)

    def test_every_repo_has_one_row(self):
        page = history.PAGE.read_text()
        table = page.split(history.BEGIN)[1].split(history.END)[0]
        for r in self.cfg["repo"]:
            rows = [x for x in table.splitlines() if f"{r['name']} (`{r['head'][:10]}`)" in x]
            self.assertEqual(len(rows), 1, r["name"])
        above = page.split(history.BEGIN)[0]
        self.assertIn("These are counts of test files, not minutes. No tests ran.", above)

    def test_no_local_paths(self):
        for file in history.DATA.glob("*.json"):
            self.assertNotRegex(file.read_text(), r"/home/user|/root/|/tmp/", file.name)


class Render(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        self.config, self.data = self.dir / "c.toml", self.dir / "data"

    def write_config(self, names):
        text = "commits = 2\n"
        for i, n in enumerate(names):
            text += f'[[repo]]\nname = "o/{n}"\nlang = "go"\nhead = "{self.head(i)}"\n'
        self.config.write_text(text)
        self.sha = hashlib.sha256(self.config.read_bytes()).hexdigest()

    @staticmethod
    def head(i):
        return f"{i:040x}"

    def put(self, i, name, commits, **extra):
        for k, c in enumerate(commits):
            c.update(commit=f"{i:020x}{k:020x}" if k else self.head(i), base=f"{i:020x}{k + 1:020x}")
        doc = {
            "name": f"o/{name}",
            "head": self.head(i),
            "config_sha256": self.sha,
            "yonk_commit": "f" * 40,
            "result": document(commits),
        }
        history.save(history.data_file(self.data, f"o/{name}"), doc | extra)

    def rows(self):
        lines = history.render(self.config, self.data).splitlines()
        return [x for x in lines if "o/" in x]

    def test_every_unusable_result_is_a_row_with_its_reason(self):
        names = ["good", "none", "failed", "head", "hash", "empty", "other", "nulls"]
        self.write_config(names)
        one = lambda: [commit()]  # noqa: E731
        self.put(0, "good", one())
        self.put(2, "failed", one(), error="timed | out")
        self.put(3, "head", one(), head="0" * 40)
        self.put(4, "hash", one(), config_sha256="old")
        self.put(5, "empty", one(), result={"commits": []})
        self.put(6, "other", one(), result=document([commit(sha="elsewhere")]))
        self.put(7, "nulls", [commit(share=None, error="gone")])
        rows = self.rows()
        self.assertEqual(len(rows), len(names))
        text = history.render(self.config, self.data)
        self.assertIn("median of the 1 repo with a result, not of all 8.", text)
        for name, why in {
            "none": "no saved result",
            "failed": "timed \\| out",
            "head": "of another commit",
            "hash": "another version of repos-history.toml",
            "empty": "lists no commit",
            "other": "yonk replayed another commit",
            "nulls": "no commit could be replayed",
        }.items():
            row = next(r for r in rows if f"o/{name} " in r)
            self.assertIn(f"no result: {why}" if name == "none" else why, row)
            self.assertNotIn("%", row)

    def test_median_repo_first_then_ascending(self):
        for n, first in ((10, 5), (9, 4), (1, 0)):
            with self.subTest(n=n):
                names = [f"r{i}" for i in range(n)]
                self.write_config(names)
                for i, name in enumerate(names):
                    self.put(i, name, [commit(share=(i, 10))])
                rows = self.rows()
                self.assertIn(f"**Median repo:** o/r{first} ", rows[0])
                rest = [int(re.search(r"o/r(\d+)", r)[1]) for r in rows[1:]]
                self.assertEqual(rest, [i for i in range(n) if i != first])
                text = history.render(self.config, self.data)
                self.assertNotIn("with a result", text)

    def test_ties_go_by_mean_then_name(self):
        row = lambda name, mean: {"name": name, "median": 0.5, "mean": mean}  # noqa: E731
        got = history.order([row("b", 0.2), row("c", 0.1), row("a", 0.2)])
        self.assertEqual([r["name"] for r in got], ["a", "c", "b"])

    def test_variance_marks_the_repo(self):
        self.write_config(["a", "b"])
        self.put(0, "a", [commit()], variance=["x.ts:1"])
        self.put(1, "b", [commit()], variance=[])
        self.assertEqual(["not reliable yet" in r for r in sorted(self.rows())], [False, True])

    def test_reasons_need_three_repos(self):
        self.write_config(["a", "b", "c"])
        full = lambda paths: commit(share=(2, 2), mode="full", reason=OUT + paths)  # noqa: E731
        self.put(0, "a", [full("go.mod, x/go.mod"), full("go.mod")])
        self.put(1, "b", [full("go.mod, a.yml")])
        self.put(2, "c", [full("sub/go.mod, b.yml")])
        text = history.render(self.config, self.data)
        self.assertIn("| `changed go.mod` | 3 | 4 |", text)
        self.assertNotIn("| `changed *.yml` |", text)

    def test_page_block(self):
        page = f"a\n{history.BEGIN}\nold\n{history.END}\nz\n"
        new = history.replace_block(page, "new")
        self.assertEqual(new, page.replace("old", "new"))
        with self.assertRaises(ValueError):
            history.replace_block("no markers", "new")


class Statistics(unittest.TestCase):
    def test_medians_and_nulls(self):
        gone = commit(share=None, error="gone")
        no_tests = commit(share=(0, 0), mode="none")
        for name, commits, median, shares in (
            ("odd", [commit(share=(k, 10)) for k in (9, 1, 2)], 0.2, 3),
            ("even", [commit(share=(k, 10)) for k in (1, 2, 4, 9)], 0.3, 4),
            ("nulls are not 0%", [commit(share=(8, 10)), gone, no_tests], 0.8, 1),
            ("zero replayed", [gone], None, 0),
        ):
            with self.subTest(name):
                s = history.stats(commits)
                self.assertEqual(s["shares"], shares)
                if median is None:
                    self.assertIsNone(s["median"])
                else:
                    self.assertAlmostEqual(s["median"], median)

    def test_contradictions_raise(self):
        for key in ("median_share", "mean_share", "full_runs", "replayed", "found"):
            doc = document([commit(), commit(mode="full", share=(2, 2))])
            doc["summary"][key] += 1
            with self.subTest(key), self.assertRaises(history.BadData):
                history.check_summary(doc)
        doc = document([commit()])
        doc["commits"][0]["selected"] = 0
        with self.assertRaises(history.BadData):
            history.check_summary(doc)

    def test_parts_are_one_chain_and_each_summary_is_checked(self):
        new, old = commit("a"), commit("b", share=(2, 2), mode="full")
        new["base"], old["base"] = "b", "c"
        saved = {"parts": [document([new]), document([old])]}
        self.assertEqual(history.stats(history.all_commits(saved))["median"], 0.75)
        for commits in ([old, new], [new, new], [new, commit("z")]):
            with self.assertRaises(history.BadData):
                history.stats(commits)

    def test_reason_kinds(self):
        for reason, kinds in (
            (OUT + "go.mod, a/go.mod, b.yml and 7 more", {"changed go.mod", "changed *.yml"}),
            (OUT + "requirements-dev.txt", {"changed requirements*.txt"}),
            (OUT + "docs/a.txt, .nvmrc, Makefile", {"changed *.txt", "changed .nvmrc", "changed Makefile"}),
            ("changes reach the Bun preload a/b.ts", {"changes reach the Bun preload"}),
            ("changed code reaches no test", {"changed code reaches no test"}),
        ):
            with self.subTest(reason):
                self.assertEqual(history.reason_kinds(reason), kinds)

    def test_code_span(self):
        self.assertEqual(history.code("a|b"), "`a\\|b`")
        self.assertEqual(history.code("a`b"), "``a`b``")


FAKE_YONK = """#!{python}
import json, os, sys, time
if "--version" in sys.argv:
    print("yonk fake"); sys.exit()
open({log!r}, "a").write("run\\n")
marker = open("marker").read().strip()
if marker == "bad":
    sys.exit("broken in " + os.getcwd())
if marker == "killed":
    block = b"x" * 300_000_000
    os.kill(os.getpid(), 9)
if marker == "slow":
    import subprocess
    tree = os.environ["TMPDIR"] + "/yonk-history-1"
    subprocess.run(["git", "worktree", "add", "-q", "--detach", tree, "HEAD"], check=True)
    time.sleep(60)
n = int(sys.argv[sys.argv.index("--history") + 1])
import subprocess
ids = subprocess.run(["git", "rev-list", "-n", str(n), "HEAD"], capture_output=True, text=True).stdout.split()
print(json.dumps({{"ids": ids, "marker": marker, "tmp": os.environ["TMPDIR"], "git_dir": os.environ.get("GIT_DIR")}}))
"""


class Runner(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name).resolve()
        self.log = self.dir / "log"
        self.yonk = self.dir / "yonk"
        self.yonk.write_text(FAKE_YONK.format(python=sys.executable, log=str(self.log)))
        self.yonk.chmod(0o755)
        patch = mock.patch.object(history, "yonk_source", return_value="f" * 40)
        patch.start()
        self.addCleanup(patch.stop)

    def git(self, cwd, *args):
        who = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]
        p = subprocess.run(["git", *who, *args], cwd=cwd, check=True, capture_output=True, text=True)
        return p.stdout.strip()

    def config(self, markers):
        text = "commits = 1\n"
        for m in markers:
            repo = self.dir / f"src-{m}"
            repo.mkdir()
            self.git(repo, "init", "-q")
            (repo / "marker").write_text(m)
            (repo / "a.ts").write_text("let a;\nclass X<in out T> {}\n")
            self.git(repo, "add", ".")
            self.git(repo, "commit", "-qm", m)
            head = self.git(repo, "rev-parse", "HEAD")
            text += f'[[repo]]\nname = "o/{m}"\nlang = "ts"\nhead = "{head}"\nurl = "file://{repo}"\n'
        (self.dir / "c.toml").write_text(text)

    def run_it(self, *extra):
        args = ["--config", self.dir / "c.toml", "--data", self.dir / "data"]
        args += ["--yonk", self.yonk, "--work", self.dir / "work", *extra]
        with contextlib.redirect_stderr(io.StringIO()):
            return history.main([str(a) for a in args])

    def saved(self, name):
        return json.loads((self.dir / "data" / f"o__{name}.json").read_text())

    def test_one_failure_saves_the_others_and_a_rerun_skips_them(self):
        self.config(["bad", "good"])
        with mock.patch.dict("os.environ", {"GIT_DIR": "/nowhere"}):
            self.assertEqual(self.run_it(), 1)
        self.assertIn("broken in <work>", self.saved("bad")["error"])
        good = self.saved("good")
        self.assertEqual(good["result"]["marker"], "good")
        self.assertEqual(good["result"]["tmp"], str(self.dir / "work/o__good/part-0/tmp"))
        self.assertIsNone(good["result"]["git_dir"])
        self.assertEqual(good["variance"], ["a.ts:2"])
        self.assertEqual(list((self.dir / "work").iterdir()), [])

        runs = lambda: len(self.log.read_text().split())  # noqa: E731
        self.assertEqual(runs(), 2)
        self.run_it()  # the error again, not the result
        self.assertEqual(runs(), 3)
        self.run_it("--only", "o/good")
        self.assertEqual(runs(), 3)
        self.run_it("--only", "o/good", "--force")
        self.assertEqual(runs(), 4)

    def test_parts_cover_every_commit_once(self):
        self.config(["good"])
        src = self.dir / "src-good"
        for i in range(6):
            self.git(src, "commit", "-q", "--allow-empty", "-m", str(i))
        head = self.git(src, "rev-parse", "HEAD")
        toml = self.dir / "c.toml"
        text = re.sub('head = ".*"', f'head = "{head}"', toml.read_text())
        toml.write_text(text.replace("commits = 1", "commits = 5"))
        self.assertEqual(self.run_it("--parts", "2"), 0)
        parts = self.saved("good")["parts"]
        self.assertEqual([len(p["ids"]) for p in parts], [3, 2])
        want = self.git(src, "rev-list", "-n", "5", "HEAD").split()
        self.assertEqual([c for p in parts for c in p["ids"]], want)

    def test_a_timeout_is_saved(self):
        self.config(["slow"])
        self.assertEqual(self.run_it("--timeout", "2"), 1)
        self.assertRegex(self.saved("slow")["error"], r"^timed out after \S+ minutes, at commit 1 of 1$")


    def test_a_kill_names_the_signal_and_the_memory(self):
        self.config(["killed"])
        self.assertEqual(self.run_it(), 1)
        self.assertRegex(
            self.saved("killed")["error"],
            r"^yonk was killed by SIGKILL after its memory grew to 0\.[3-9] GiB$",
        )


class Source(unittest.TestCase):
    def test_edited_source_is_refused(self):
        with mock.patch.object(history, "git", return_value=" M crates/x.rs\n"):
            with self.assertRaises(SystemExit):
                history.yonk_source()


if __name__ == "__main__":
    unittest.main()
