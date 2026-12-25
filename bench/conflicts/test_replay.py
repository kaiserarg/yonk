"""Tests for replay.py. No network: python3 -m unittest discover -s bench/conflicts"""

import contextlib
import hashlib
import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("conflicts_replay", os.path.join(HERE, "replay.py"))
replay = importlib.util.module_from_spec(spec)
sys.modules["conflicts_replay"] = replay
spec.loader.exec_module(replay)

# Stands in for yonk: per file, answers with DIR/<name>.<side in %A>, else with
# DIR/<name>, else leaves the conflict. A file named `crash` makes it exit 101.
FAKE = r"""#!/bin/sh
dir=$(dirname "$0")
case "$1" in
  --version) echo "yonk fake" ;;
  setup) echo "* merge=yonk" >>.gitattributes ;;
  merge)
    [ ! -e "$dir/crash" ] || exit 101
    [ ! -e "$dir/kill" ] || exit 200
    name=$(basename "$5") side=theirs
    if grep -q OURS "$3"; then side=ours; fi
    for f in "$dir/$name.$side" "$dir/$name"; do
      if [ -e "$f" ]; then cp "$f" "$3"; exit 0; fi
    done
    exit 1 ;;
esac
"""
RIGHT = b"let a = 1;\nlet b = 2;\n"
WRONG = b"let a = 1;\n"
UNSURE = b"let b = 2;\n"


def sh_git(repo, *args):
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    for who in ("AUTHOR", "COMMITTER"):
        env |= {f"GIT_{who}_NAME": "t", f"GIT_{who}_EMAIL": "t@t.invalid", f"GIT_{who}_DATE": "1700000000 +0000"}
    return subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True, text=True, env=env).stdout.strip()


def commit(repo, files, *parents):
    for name, text in files.items():
        os.makedirs(os.path.dirname(os.path.join(repo, name)), exist_ok=True)
        with open(os.path.join(repo, name), "w", newline="") as f:
            f.write(text)
    sh_git(repo, "add", "-A")
    return sh_git(repo, "commit-tree", sh_git(repo, "write-tree"), "-m", "x", *(x for p in parents for x in ("-p", p)))


def result(verdict, data, path="a.ts"):
    return {"tool": "weave", "verdict": verdict, "sha256": hashlib.sha256(data).hexdigest(),
            replay.SAME_CODE: replay.token_hash(path, data)}


class ReplayTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        env = mock.patch.dict(os.environ)  # main() switches the user's git settings off
        env.start()
        self.addCleanup(env.stop)
        self.dir = tmp.name
        self.bin = os.path.join(self.dir, "bin")
        os.mkdir(self.bin)
        self.yonk = os.path.join(self.bin, "yonk")
        with open(self.yonk, "w") as f:
            f.write(FAKE)
        os.chmod(self.yonk, 0o755)
        self.cache = os.path.join(self.dir, "cache")
        self.remote = os.path.join(self.dir, "remote")
        os.mkdir(self.remote)
        sh_git(self.remote, "init", "--quiet")
        for k in ("allowAnySHA1InWant", "allowFilter"):
            sh_git(self.remote, "config", f"uploadpack.{k}", "true")
        self.base = commit(self.remote, {"a.ts": "BASE\n", "alone.txt": "1\n", "sub/package.json": "{}\n"})
        self.ours = commit(self.remote, {"a.ts": "OURS\n"}, self.base)
        self.theirs = commit(self.remote, {"a.ts": "THEIRS\n", "alone.txt": "2\n"}, self.base)
        self.merged = commit(self.remote, {"a.ts": "MERGED\n"}, self.ours, self.theirs)
        sh_git(self.remote, "update-ref", "HEAD", self.merged)
        self.results = [result("right", RIGHT), result("false_clean", WRONG), result("unsure", UNSURE)]
        self.cases = os.path.join(self.dir, "cases.json")
        self.status = os.path.join(self.dir, "status.json")
        self.write_cases()

    def write_cases(self, path="a.ts", **merge):
        m = {"repo": "o/r", "url": "file://" + self.remote, "merge": self.merged,
             "parents": [self.ours, self.theirs], "base": self.base, "pr": 1, **merge}
        case = {"repo": "o/r", "merge": m["merge"], "path": path, "reason": "same_entity_both_sides",
                "detail": "nested_insert", "results": self.results}
        with open(self.cases, "w") as f:
            json.dump({"run": "r", "merges": [m], "cases": [case]}, f)

    def reply(self, data, name="a.ts"):
        with open(os.path.join(self.bin, name), "wb") as f:
            f.write(data)

    def run_main(self, *args):
        text, err = io.TextIOWrapper(io.BytesIO(), write_through=True), io.StringIO()
        with contextlib.redirect_stdout(text), contextlib.redirect_stderr(err):
            code = replay.main(["--yonk", self.yonk, "--cache", self.cache, *args], self.cases, self.status)
        return code, text.buffer.getvalue().decode() + err.getvalue()

    def test_states_and_exit_codes(self):
        for name, data, state, code in (
            ("right", RIGHT, "right", 0),
            ("same tokens", b"  let a = 1;\n\n\n  let b = 2;\n", "right (same tokens)", 0),
            ("wrong", WRONG, "wrong", 1),
            ("same tokens as a wrong one", b"let a  = 1;\n\n", "wrong", 1),
            ("unread", b"let c = 3;\n", "needs a check", 0),
            ("read, but unsure", UNSURE, "needs a check", 0),
            ("equal to one side", b"OURS\n", "needs a check", 0),
            ("conflict", None, "conflict", 0),
        ):
            with self.subTest(name):
                if data is None:
                    os.unlink(os.path.join(self.bin, "a.ts"))
                else:
                    self.reply(data)
                got, text = self.run_main("--save")
                self.assertEqual(got, code, text)
                with open(self.status) as f:
                    saved = json.load(f)
                self.assertEqual([x["state"] for x in saved["files"]], [state])
                self.assertEqual(saved["counts"], {state: 1})
                self.assertIn(state, text)

    def test_the_old_and_the_new_name_of_the_token_hash_are_read(self):
        def named(name, r):
            return {name if k == replay.SAME_CODE else k: v for k, v in r.items()}
        # One entry of each name; which verdict has which must not matter.
        for right, wrong in (("tokens", "same_code_sha256"), ("same_code_sha256", "tokens")):
            self.results = [named(right, result("right", RIGHT)), named(wrong, result("false_clean", WRONG))]
            self.assertEqual([[k for k in r if k in ("tokens", "same_code_sha256")] for r in self.results],
                             [[right], [wrong]])
            self.write_cases()
            for data, state, code in ((b"  let a = 1;\n\n  let b = 2;\n", "right (same tokens)", 0),
                                      (b"let a  = 1;\n\n", "wrong", 1)):
                with self.subTest(right=right, state=state):
                    self.reply(data)
                    got, text = self.run_main()
                    self.assertEqual(got, code, text)
                    self.assertTrue(text.startswith(state + " "), text)

    def test_show_prints_a_verdict_line_with_the_new_name(self):
        data = b"let c = 3;\n"
        self.reply(data)
        code, text = self.run_main("--show", "a.ts")
        self.assertEqual(code, 0, text)
        [line] = [json.loads(x) for x in text.splitlines() if x.startswith('{"tool"')]
        self.assertEqual(line, {"tool": "yonk", "verdict": "right | false_clean | unsure",
                                "sha256": hashlib.sha256(data).hexdigest(),
                                "same_code_sha256": replay.token_hash("a.ts", data)})

    def test_the_worse_order_counts_and_both_are_printed(self):
        for ours, theirs, state, code in ((RIGHT, None, "conflict", 0), (RIGHT, b"new\n", "needs a check", 0),
                                          (WRONG, RIGHT, "wrong", 1), (RIGHT, WRONG, "wrong", 1)):
            with self.subTest(state=state):
                for side, data in (("ours", ours), ("theirs", theirs)):
                    if data is not None:
                        self.reply(data, "a.ts." + side)
                got, text = self.run_main()
                self.assertEqual(got, code)
                self.assertTrue(text.split("\n", 1)[0].startswith(state) or "\n" + state in text, text)
                self.assertRegex(text, r"\(ours<-theirs: .*, theirs<-ours: .*\)")

    def test_a_second_run_needs_no_remote(self):
        self.reply(RIGHT)
        self.assertEqual(self.run_main()[0], 0)
        self.assertEqual(os.listdir(self.cache), ["merges"])  # the clone is gone
        shutil.rmtree(self.remote)
        code, text = self.run_main()
        self.assertEqual(code, 0, text)
        self.assertNotIn("rebuilt", text)
        # Yonk's result is never cached.
        self.reply(WRONG)
        self.assertEqual(self.run_main()[0], 1)

    def test_the_tiny_repo_holds_what_the_drivers_read(self):
        self.run_main()
        [entry] = os.listdir(os.path.join(self.cache, "merges", "o-r"))
        repo = os.path.join(self.cache, "merges", "o-r", entry, "repo")
        self.assertEqual(sh_git(repo, "ls-tree", "-r", "--name-only", "ours").split(), ["a.ts", "sub/package.json"])
        self.assertEqual(sh_git(repo, "merge-base", "ours", "theirs"), sh_git(repo, "rev-parse", "base"))

    def test_a_cache_inside_the_repo_is_refused(self):
        link = os.path.join(self.dir, "link")
        os.symlink(HERE, link)
        for path in (os.path.join(HERE, "cache"), replay.ROOT, os.path.join(link, "cache")):
            with self.subTest(path):
                self.cache = path
                code, text = self.run_main()
                self.assertEqual(code, 2)
                self.assertIn("inside this repo", text)
        self.assertFalse(os.path.exists(os.path.join(HERE, "cache")))

    def test_a_crash_is_never_a_result(self):
        # git keeps ours when the driver dies, and ours can be a right result.
        self.results = [result("right", b"OURS\n"), result("right", b"THEIRS\n")]
        self.write_cases()
        for how in ("crash", "kill"):
            with self.subTest(how):
                self.reply(b"", how)
                code, text = self.run_main("--save")
                self.assertEqual(code, 2)
                with open(self.status) as f:
                    self.assertEqual(json.load(f)["counts"], {"failed": 1})
                os.unlink(os.path.join(self.bin, how))
        self.yonk = os.path.join(self.dir, "none")
        code, text = self.run_main()
        self.assertEqual(code, 2)
        self.assertIn("cargo build", text)

    def test_what_cannot_be_rebuilt(self):
        self.reply(RIGHT)
        for name, path, merge in (
            ("missing commit", "a.ts", {"parents": [self.ours, "0" * 39 + "1"]}),
            ("no remote", "a.ts", {"url": "file:///nonexistent"}),
            ("git merges it", "alone.txt", {}),
        ):
            with self.subTest(name):
                self.write_cases(path, **merge)
                code, text = self.run_main()
                self.assertEqual(code, 2, text)
                self.assertIn("cannot rebuild", text)
        # A failure is not cached.
        self.write_cases()
        self.assertEqual(self.run_main()[0], 0)

    def test_only_shape_and_show(self):
        self.reply(b"let c = 3;\n")
        for args, code in ((["--only", "o/r"], 0), (["--only", "o/x"], 2),
                           (["--shape", "same_entity_both_sides"], 0),
                           (["--shape", "same_entity_both_sides/nested_insert"], 0),
                           (["--shape", "same_entity_both_sides/both_inserted"], 2)):
            with self.subTest(args):
                self.assertEqual(self.run_main(*args)[0], code)
        for name in ("a.ts", self.merged[:7] + ":a.ts"):
            code, text = self.run_main("--show", name)
            self.assertEqual(code, 0)
            for part in ("BASE", "OURS", "THEIRS", "let c = 3;", hashlib.sha256(b"let c = 3;\n").hexdigest()):
                self.assertIn(part, text)
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            self.run_main("--save", "--only", "o/r")
        self.assertFalse(os.path.exists(self.status))

    def test_show_asks_which_merge(self):
        with open(self.cases) as f:
            doc = json.load(f)
        doc["cases"].append({**doc["cases"][0], "merge": "f" * 40})
        with open(self.cases, "w") as f:
            json.dump(doc, f)
        code, text = self.run_main("--show", "a.ts")
        self.assertEqual(code, 2)
        self.assertIn("f" * 12 + ":a.ts", text)


class TokenTest(unittest.TestCase):
    def same(self, path, a, b):
        x, y = replay.token_hash(path, a.encode()), replay.token_hash(path, b.encode())
        return x is not None and x == y

    def test_layouts_that_match(self):
        for path, a, b in (
            ("a.ts", "f(a, b);\n", "f(\n  a,\n  b\n);\n"),
            ("a.ts", "a\n\n\nb\n", "a\nb"),
            ("a.ts", "if (x) {\n  y\n}", "if (x) {\n      y\n}"),
            ("a.ts", "x = `a ${b(`c`)} d`\n\n", "x  =  `a ${b(`c`)} d`"),
            ("a.go", "a\tint\n", "a   int\n"),
            ("a.json", '{"a": 1}', '{\n  "a": 1\n}\n'),
            ("a.tsx", "<a>\n  b c\n</a>\n", "<a>\n\n    b c  \n</a>"),
        ):
            with self.subTest(path=path, a=a):
                self.assertTrue(self.same(path, a, b))

    def test_layouts_that_do_not_match(self):
        for path, a, b in (
            ("a.ts", "a\r\nb\r\n", "a\nb\n"),
            ("a.ts", "'a  b'", "'a b'"),
            ("a.ts", "`a  b`", "`a b`"),
            ("a.ts", "`${a}  b`", "`${a} b`"),
            ("a.ts", "return\nx", "return x"),
            ("a.ts", "a\n(b)", "a(b)"),
            ("a.ts", "// a\nb()", "// a b()"),
            ("a.ts", "a + +b", "a ++b"),
            ("a.ts", "x = /a  b/", "x = /a b/"),
            ("a.go", "`a  b`", "`a b`"),
            ("a.go", "//go:build x\n\npackage a", "//go:build x\npackage a"),
            ("a.tsx", "<a>b c</a>", "<a>bc</a>"),
            ("a.tsx", "<a>b\nc</a>", "<a>b c</a>"),
            ("a.py", "a = 1\n", "a  = 1\n"),
            ("a.py", "a = 1\n", "a = 1\n"),  # only the exact hash counts
            ("a.yml", "a: 1\n", "a:  1\n"),
        ):
            with self.subTest(path=path, a=a):
                self.assertFalse(self.same(path, a, b))

    def test_what_cannot_be_read_for_sure(self):
        for path, data in (("a.ts", b"it's"), ("a.ts", b"`a"), ("a.ts", b"/* a"), ("a.ts", b"x = /'/"),
                           ("a.ts", b"\xff"), ("a.go", b"`a"), ("a.tsx", b"<a>don't</a>")):
            with self.subTest(data):
                self.assertIsNone(replay.token_hash(path, data))


class CommittedTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with open(replay.CASES) as f:
            cls.doc = json.load(f)
        with open(replay.STATUS) as f:
            cls.status = json.load(f)

    def test_cases_are_the_losses_and_false_clean_files_of_the_run(self):
        self.assertEqual(len(self.doc["cases"]), 85)
        want = replay.list_cases(replay.RUN, self.doc["cases"])
        self.assertEqual(want["merges"], self.doc["merges"])
        for c in self.doc["cases"]:
            for r in c["results"]:
                r = dict(r)
                self.assertIn(r["verdict"], ("right", "false_clean", "unsure"))
                self.assertRegex(r["sha256"], "^[0-9a-f]{64}$")
                self.assertRegex(replay.same_code(r) or "0" * 64, "^[0-9a-f]{64}$")

        def bare(doc):
            names = (replay.SAME_CODE, replay.OLD_SAME_CODE)
            return [{**c, "results": [{k: v for k, v in r.items() if k not in names} for r in c["results"]]}
                    for c in doc["cases"]]
        self.assertEqual(bare(want), bare(self.doc))
        # --make-cases writes the new name.
        self.assertTrue(all(replay.SAME_CODE in r for c in want["cases"] for r in c["results"] if r["tool"] != "yonk"))

    def test_only_ids_paths_and_hashes_are_committed(self):
        self.assertEqual(set(self.doc), {"run", "merges", "cases"})
        for m in self.doc["merges"]:
            self.assertLessEqual(set(m), set(replay.MERGE_KEYS))
        for c in self.doc["cases"]:
            self.assertEqual(set(c), {"repo", "merge", "path", "reason", "detail", "results"})
            for r in c["results"]:
                self.assertIn(set(r) - {"tool", "verdict", "sha256"}, ({replay.SAME_CODE}, {replay.OLD_SAME_CODE}))
                self.assertLessEqual({"tool", "verdict", "sha256"}, set(r))

    def test_status_and_readme_cover_every_case(self):
        def key(x):
            return x["repo"], x["merge"], x["path"]
        self.assertEqual([key(x) for x in self.status["files"]], [key(c) for c in self.doc["cases"]])
        with open(os.path.join(HERE, "README.md")) as f:
            readme = f.read()
        unread = [c for c in self.doc["cases"] if not c["results"]]
        merged = [x for x in self.status["files"] if x["state"].startswith("right")]
        for x in merged + unread:
            self.assertIn(f"`{x['path']}` ({x['merge'][:10]})", readme)


if __name__ == "__main__":
    unittest.main()
