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


class WithRemote(unittest.TestCase):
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
            json.dump({"runs": ["r"], "merges": [m], "cases": [case]}, f)

    def reply(self, data, name="a.ts"):
        with open(os.path.join(self.bin, name), "wb") as f:
            f.write(data)

    def run_main(self, *args):
        text, err = io.TextIOWrapper(io.BytesIO(), write_through=True), io.StringIO()
        with contextlib.redirect_stdout(text), contextlib.redirect_stderr(err):
            code = replay.main(["--yonk", self.yonk, "--cache", self.cache, *args], self.cases, self.status)
        return code, text.buffer.getvalue().decode() + err.getvalue()


class ReplayTest(WithRemote):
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

    def test_the_tiny_repo_holds_what_the_cross_file_rule_reads(self):
        call = "BASE\nTHEIRS\n  this.registry.unregister(id);\n  this.registry.close?.(id);\n"
        registry = "class R {\n  unregister(id) {}\n  close(id) {}\n}\n"
        base = commit(self.remote, {
            "a.ts": "BASE\n", "registry.ts": registry, "one_side.ts": "1\n", "one_side.py": "1\n",
            "definer.js": "export class Other {\n  close() {}\n}\n",
            "caller.ts": "x.unregister(1); x.close(1);\n", "unrelated.ts": "unregistered();\n",
            "definer.py": "def unregister():\n    pass\n"}, self.base)
        ours = commit(self.remote, {"a.ts": "BASE\nOURS\n", "registry.ts": "class R {}\n"}, base)
        sh_git(self.remote, "reset", "--quiet", "--hard", base)
        theirs = commit(self.remote, {"a.ts": call, "one_side.ts": "2\n", "one_side.py": "2\n"}, base)
        self.merged = commit(self.remote, {"a.ts": "MERGED\n"}, ours, theirs)
        sh_git(self.remote, "update-ref", "HEAD", self.merged)
        self.write_cases(parents=[ours, theirs], base=base)
        code, text = self.run_main()
        self.assertEqual(code, 0, text)
        [entry] = os.listdir(os.path.join(self.cache, "merges", "o-r"))
        repo = os.path.join(self.cache, "merges", "o-r", entry, "repo")
        # Changed files of a.ts's language, and the unchanged one that could
        # define a deleted method; not one that only calls it.
        for side in ("base", "ours", "theirs"):
            self.assertEqual(sh_git(repo, "ls-tree", "-r", "--name-only", side).split(),
                             ["a.ts", "definer.js", "one_side.ts", "registry.ts", "sub/package.json"])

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


class TwoRunsTest(WithRemote):
    """--make-cases with two run directories."""

    def setUp(self):
        super().setUp()
        self.second = commit(self.remote, {"a.ts": "MERGED 2\n"}, self.ours, self.theirs)
        sh_git(self.remote, "update-ref", "refs/heads/second", self.second)
        self.runs = [self.write_run("one", self.merged, "right", RIGHT, "left"),
                     self.write_run("two", self.second, "false_clean", WRONG, "left")]
        # Rivals that always answer the same: `weave O A B ..`, `mergiraf merge --git O A B ..`.
        for tool, n, data in (("weave", 2, RIGHT), ("mergiraf", 4, WRONG)):
            with open(os.path.join(self.bin, tool + ".out"), "wb") as f:
                f.write(data)
            path = os.path.join(self.bin, tool)
            with open(path, "w") as f:
                f.write(f'#!/bin/sh\ncp "$0.out" "${n}"\n')
            os.chmod(path, 0o755)

    def write_run(self, name, merge, verdict, data, yonk, repo="o/r"):
        """A run where one rival merges a.ts and Yonk left it, or `merged` it."""
        d = os.path.join(self.dir, name)
        os.mkdir(d)
        tool = "weave" if verdict == "right" else "mergiraf"
        with open(os.path.join(d, "corpus.toml"), "w") as f:
            f.write(f'[[merge]]\nrepo = "{repo}"\nurl = "file://{self.remote}"\npr = 1\nmerge = "{merge}"\n'
                    f'parents = ["{self.ours}", "{self.theirs}"]\nbase = "{self.base}"\n')
        for t in ("yonk", "weave", "mergiraf"):
            left = ["a.ts"] if t != tool and (t != "yonk" or yonk == "left") else []
            m = {"commit": merge, "git_conflicted_files": ["a.ts"], "yonk_conflicted_files": left}
            if t == "yonk" and left:
                m["why"] = [{"path": "a.ts", "reason": "toplevel_region"}]
            with open(os.path.join(d, "o-r" + ("" if t == "yonk" else "@" + t) + ".bench.json"), "w") as f:
                json.dump({"merges": [m]}, f)
        with open(os.path.join(d, "checks.json"), "w") as f:
            json.dump([{"tool": tool, "merge": merge, "path": "a.ts", "verdict": verdict,
                        "result_sha256": hashlib.sha256(data).hexdigest()}], f)
        return d

    def make(self):
        return self.run_main("--make-cases", "--weave", os.path.join(self.bin, "weave"), "--mergiraf",
                             os.path.join(self.bin, "mergiraf"), "--run", self.runs[0], "--run", self.runs[1])

    def test_make_cases_reads_both_runs(self):
        os.unlink(self.cases)
        code, text = self.make()
        self.assertEqual(code, 0, text)
        self.assertIn("wrote 2 files in 2 merges; 0 results not confirmed", text)
        with open(self.cases) as f:
            doc = json.load(f)
        self.assertEqual(doc["runs"], ["one", "two"])
        self.assertEqual([m["merge"] for m in doc["merges"]], [self.merged, self.second])
        self.assertEqual([(c["merge"], c["results"]) for c in doc["cases"]],
                         [(self.merged, [result("right", RIGHT)]),
                          (self.second, [{**result("false_clean", WRONG), "tool": "mergiraf"}])])
        # Both are replayed; the false clean result must not come back.
        self.reply(WRONG)
        code, text = self.run_main("--save")
        self.assertEqual(code, 1, text)
        with open(self.status) as f:
            self.assertEqual([x["state"] for x in json.load(f)["files"]], ["needs a check", "wrong"])

    def test_make_cases_keeps_what_was_read_by_hand(self):
        os.unlink(self.cases)
        self.assertEqual(self.make()[0], 0)
        with open(self.cases) as f:
            doc = json.load(f)
        # An old line with the old name, and a verdict on Yonk's own result.
        [r] = doc["cases"][0]["results"]
        r[replay.OLD_SAME_CODE] = r.pop(replay.SAME_CODE)
        doc["cases"][1]["results"].append({**result("unsure", UNSURE), "tool": "yonk"})
        with open(self.cases, "w") as f:
            json.dump(doc, f)
        for _ in range(2):
            code, text = self.make()
            self.assertEqual(code, 0, text)
            with open(self.cases) as f:
                self.assertEqual(json.load(f), doc)

    def test_a_file_in_both_runs_is_one_case(self):
        third = self.write_run("three", self.merged, "false_clean", WRONG, "left")
        doc = replay.list_cases([self.runs[0], third])
        self.assertEqual(len(doc["merges"]), 1)
        [case] = doc["cases"]
        self.assertEqual([(r["tool"], r["verdict"]) for r in case["results"]],
                         [("weave", "right"), ("mergiraf", "false_clean")])
        self.assertEqual(len(replay.list_cases([third, third])["cases"][0]["results"]), 1)

    def test_a_false_clean_file_yonk_merged_is_a_case(self):
        d = self.write_run("three", self.merged, "false_clean", WRONG, "merged")
        [case] = replay.list_cases([d])["cases"]
        self.assertEqual((case["reason"], case["detail"]), ("merged", None))

    def test_run_is_only_for_make_cases(self):
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            self.run_main("--run", self.runs[0])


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

    def test_cases_are_the_losses_and_false_clean_files_of_both_runs(self):
        self.assertEqual([len(replay.run_cases(run)) for run in replay.RUNS], [18, 85])
        self.assertEqual(len(self.doc["cases"]), 103)
        for c in self.doc["cases"]:
            for r in c["results"]:
                self.assertIn(r["verdict"], ("right", "false_clean", "unsure"))
                self.assertRegex(r["sha256"], "^[0-9a-f]{64}$")
                self.assertRegex(replay.same_code(r) or "0" * 64, "^[0-9a-f]{64}$")
        # --make-cases changes nothing it already wrote, neither a verdict nor a hash.
        self.assertEqual(replay.list_cases(replay.RUNS, self.doc["cases"]), self.doc)

    def test_the_cases_of_the_newer_run(self):
        keys = {(c["merge"], c["path"]) for _, c in replay.run_cases(replay.RUNS[0])}
        new = [c for c in self.doc["cases"] if (c["merge"], c["path"]) in keys]
        self.assertEqual({c["repo"] for c in new},
                         {"home-assistant/core+pairs", "microsoft/vscode+pairs", "supabase/supabase+pairs"})
        with open(os.path.join(replay.RUNS[0], "checks.json")) as f:
            checks = json.load(f)
        for c in new:
            # Right for a rival, or only false clean: a result that must not come back.
            said = {(x["tool"], x["verdict"]) for x in checks if (x["merge"], x["path"]) == (c["merge"], c["path"])}
            right = any(v == "right" for t, v in said if t != "yonk")
            self.assertTrue(right or {v for _, v in said} == {"false_clean"}, c["path"])
            self.assertLessEqual(said, {(r["tool"], r["verdict"]) for r in c["results"]})
            for r in c["results"]:
                self.assertNotIn(replay.OLD_SAME_CODE, r)

    def test_only_ids_paths_and_hashes_are_committed(self):
        self.assertEqual(set(self.doc), {"runs", "merges", "cases"})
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
