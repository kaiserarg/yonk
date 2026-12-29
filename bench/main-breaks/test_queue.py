"""Tests for bench/main-breaks/queue.py. No network:

    python3 -m unittest discover -s bench/main-breaks

The tests in LocalRepo run the real `yonk queue`: YONK_BIN, else
target/{debug,release}/yonk. Without a binary they are skipped.
"""

import os
import sys

# Import the standard library's `queue` before anything can find ours.
HERE = os.path.dirname(os.path.abspath(__file__))
_path = sys.path[:]
sys.path[:] = [p for p in sys.path if os.path.abspath(p or ".") != HERE]
import queue as _stdlib_queue  # noqa: F401
sys.path[:] = _path

import argparse
import contextlib
import hashlib
import importlib.util
import io
import re
import subprocess
import tempfile
import tomllib
import unittest
from unittest import mock


def load(name):
    spec = importlib.util.spec_from_file_location("mb_" + name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    sys.modules["mb_" + name] = mod
    spec.loader.exec_module(mod)
    return mod


mbq = load("queue")
ROOT = os.path.dirname(os.path.dirname(HERE))


def find_yonk():
    if os.environ.get("YONK_BIN"):
        return os.path.abspath(os.environ["YONK_BIN"])
    for kind in ("debug", "release"):
        path = os.path.join(ROOT, "target", kind, "yonk")
        if os.path.exists(path):
            return path
    return None


YONK = find_yonk()


def sh(repo, *args):
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
    return subprocess.run(["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args],
                          check=True, capture_output=True, text=True, env=env).stdout.strip()


class Repo(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.dir, self.repo = t.name, os.path.join(t.name, "r")
        subprocess.run(["git", "init", "-q", "-b", "main", self.repo], check=True)
        self.start = self.commit("start", **{"lib.ts": LIB, "notes.txt": "one\ntwo\nthree\n"})

    def commit(self, message, **files):
        for name, text in files.items():
            with open(os.path.join(self.repo, name), "w") as f:
                f.write(text)
        sh(self.repo, "add", "-A")
        sh(self.repo, "commit", "-q", "--allow-empty", "-m", message)
        return sh(self.repo, "rev-parse", "HEAD")

    def branch(self, name, at=None, **files):
        sh(self.repo, "checkout", "-q", "-b", name, at or self.start)
        return self.commit(name, **files)


LIB = "export function total(xs: number[]) {\n  return xs.length;\n}\n"
CALLER = 'import { total } from "./lib";\n\nexport function report() {\n  return total([1]);\n}\n'


@unittest.skipUnless(YONK, "no yonk binary: set YONK_BIN or run cargo build -p yonk")
class LocalRepo(Repo):
    """A caught, a missed and an ordinary pair, through the real queue."""

    def run_pair(self, h1, h2, order):
        run = mbq.run_queue(self.repo, YONK, self.start, [h1, h2], order, timeout=120)
        return run, mbq.classify(run)

    def both_orders(self, h1, h2):
        for order in mbq.ORDERS:
            with self.subTest(order=order):
                yield order, *self.run_pair(h1, h2, order)

    def test_a_caught_pair_loses_its_later_pr_to_the_check(self):
        one = self.branch("rename", **{"lib.ts": LIB.replace("total", "sum")})
        two = self.branch("caller", **{"report.ts": CALLER})
        for order, run, got in self.both_orders(one, two):
            self.assertEqual(got["result"], "ejected", run)
            [e] = got["ejections"]
            self.assertEqual((e["pr"], e["by"], e["alone"]), (order[1], "check", False))
            self.assertIn("total", e["reason"])
            [c] = run["checks"]
            self.assertIn("total", [f["symbol"] for f in c["then"]["findings"]])
            self.assertEqual(c["start"]["findings"], [])
            self.assertTrue(run["git"]["clean"])

    def test_a_missed_pair_lands(self):
        one = self.branch("value", **{"lib.ts": LIB.replace("xs.length", "-xs.length")})
        two = self.branch("caller", **{"report.ts": CALLER.replace("total([1])", "total([1]) === 1")})
        for _, run, got in self.both_orders(one, two):
            self.assertEqual(got, {"result": "landed"}, run)

    def test_an_ordinary_pair_lands_as_git_merges_it(self):
        one = self.branch("a", **{"a.ts": "export const a = 1;\n"})
        two = self.branch("b", **{"b.ts": "export const b = 1;\n"})
        for _, run, got in self.both_orders(one, two):
            self.assertEqual(got, {"result": "landed"}, run)
            self.assertEqual(run["final_tree"], run["git"]["tree"])

    def test_a_text_conflict_is_no_check(self):
        one = self.branch("x", **{"notes.txt": "one\nX\nthree\n"})
        two = self.branch("y", **{"notes.txt": "one\nY\nthree\n"})
        for order, run, got in self.both_orders(one, two):
            [e] = got["ejections"]
            self.assertEqual((e["pr"], e["by"], e["alone"]), (order[1], "conflict", False))
            self.assertEqual(run["git"], {"clean": False, "conflicts": ["notes.txt"]})

    def test_a_pr_broken_against_main_is_ejected_alone(self):
        old = self.start
        caller = self.branch("caller", **{"report.ts": CALLER})
        sh(self.repo, "checkout", "-q", "main")
        self.start = self.commit("rename", **{"lib.ts": LIB.replace("total", "sum")})
        other = self.branch("other", old, **{"other.txt": "x\n"})
        _, got = self.run_pair(caller, other, [1, 2])
        [e] = got["ejections"]
        self.assertEqual((e["pr"], e["by"], e["alone"]), (1, "check", True))

    def test_a_second_run_does_not_see_the_first(self):
        one = self.branch("a", **{"a.txt": "a\n"})
        two = self.branch("b", **{"b.txt": "b\n"})
        runs = [self.run_pair(one, two, [1, 2])[0] for _ in range(2)]
        self.assertEqual(runs[0]["final_tree"], runs[1]["final_tree"])
        self.assertEqual([len(r["log"]) for r in runs], [1, 1])


class Classify(unittest.TestCase):
    LANDED = {"event": "landed", "prs": [1], "commit": "c", "base": "b"}

    def ejected(self, reason):
        return {"exits": [0, 0, 0, 0], "left": [], "log": [self.LANDED, {"event": "ejected", "pr": 2, "reason": reason}]}

    def test_results(self):
        both = {**self.LANDED, "prs": [1, 2]}
        ok = {"exits": [0, 0, 0, 0], "left": []}
        self.assertEqual(mbq.classify({**ok, "log": [both]}), {"result": "landed"})
        for reason, by in (("yonk check: 1 finding(s), first: x", "check"), ("PR #2 conflicts with main + #2: a", "conflict")):
            got = mbq.classify(self.ejected(reason))
            self.assertEqual([(e["pr"], e["by"], e["alone"]) for e in got["ejections"]], [(2, by, False)])
        first = {**ok, "log": [{"event": "ejected", "pr": 2, "reason": "yonk check: x"}, self.LANDED]}
        self.assertTrue(mbq.classify(first)["ejections"][0]["alone"])

    def test_everything_else_is_an_error(self):
        both = {**self.LANDED, "prs": [1, 2]}
        good = {"exits": [0, 0, 0, 0], "left": [], "log": [both]}
        cases = {
            "recorded": {**good, "error": "3 objects missing"}, "exit": {**good, "exits": [0, 0, 1]},
            "timeout": {**good, "exits": [0, 0, None]}, "no log": {"exits": [0, 0, 0, 0]}, "empty": {},
            "leftover": {**good, "left": [2]}, "one PR gone": {**good, "log": [self.LANDED]},
            "tests failed": self.ejected("tests failed (exit status: 1)"),
            "already on main": self.ejected("already on main"),
            "not found": self.ejected("head abc not found"),
            "no history": self.ejected("no common history with main")}
        for name, run in cases.items():
            with self.subTest(name):
                self.assertEqual(mbq.classify(run)["result"], "error")


class Pairs(Repo):
    def test_a_change_without_a_pull_request_is_replayed_without_the_first(self):
        sh(self.repo, "checkout", "-q", "main")
        first = self.commit("first", **{"a.txt": "a\n"})
        second = self.commit("second", **{"b.txt": "b\n"})
        pair, two = mbq.real_pair(self.repo, first, second, fetch_head=False)
        self.assertEqual((pair["start"], pair["head_kind"], two), (self.start, ["landed", "replayed"], None))
        head = pair["heads"][1]
        self.assertEqual(sh(self.repo, "rev-parse", head + "^"), self.start)
        self.assertEqual(sh(self.repo, "diff", "--name-only", self.start, head), "b.txt")
        self.assertEqual(mbq.real_pair(self.repo, first, second, fetch_head=False)[0], pair)

    def test_pull_request_heads_are_used_when_they_give_what_landed(self):
        heads = [self.branch(n, **{n: "x\n"}) for n in ("a", "b")]
        sh(self.repo, "checkout", "-q", "main")
        shas = []
        for i, n in enumerate(("a", "b"), 1):
            sh(self.repo, "update-ref", f"refs/yonk/pull/{i}", heads[i - 1])
            shas.append(self.commit(f"add {n} (#{i})", **{n: "x\n"}))
        pair, two = mbq.real_pair(self.repo, *shas, fetch_head=False)
        self.assertEqual((pair["heads"], pair["head_kind"]), (heads, ["pr", "pr"]))
        self.assertEqual(two["base"], shas[0])
        # A head that already has the first change was tested with it: no pair.
        sh(self.repo, "update-ref", "refs/yonk/pull/2", shas[1])
        sh(self.repo, "commit", "-q", "--amend", "-m", "add b (#2)", "--allow-empty")
        sh(self.repo, "checkout", "-q", "b")
        sh(self.repo, "merge", "-q", "-m", "update", shas[0])
        sh(self.repo, "update-ref", "refs/yonk/pull/2", "HEAD")
        with self.assertRaises(mbq.PairError):
            mbq.real_pair(self.repo, *shas, fetch_head=False)

    def test_the_clone_is_deleted_even_when_a_run_fails(self):
        def clone(work, repo, head, url=None):
            path = mbq.collect.clone_path(work, repo)
            os.makedirs(path)
            return path
        a = argparse.Namespace(only="temporalio/temporal", work=self.dir, yonk="y", yonk_commit="c", retry=False, timeout=1)
        with mock.patch.object(mbq.collect, "ensure_clone", clone), mock.patch.object(mbq, "DATA", self.dir), \
                mock.patch.object(mbq, "queued", side_effect=KeyError("boom")):
            with self.assertRaises(KeyError):
                mbq.run_repo(mbq.collect.load_config(), a)
        self.assertFalse(os.path.exists(mbq.collect.clone_path(self.dir, a.only)))


class Shadowing(unittest.TestCase):
    def test_importing_queue_from_this_directory_gives_the_standard_module(self):
        code = "import sys; sys.path.insert(0, sys.argv[1]); import queue, concurrent.futures as f; " \
               "f.ThreadPoolExecutor; print(queue.SimpleQueue.__name__, hasattr(queue, 'run_queue'))"
        p = subprocess.run([sys.executable, "-I", "-c", code, HERE], capture_output=True, text=True)
        self.assertEqual(p.stdout.strip(), "SimpleQueue False", p.stderr)


class SavedData(unittest.TestCase):
    """What is committed under queue-data/, against the acceptance criteria."""

    SAMPLE, PAIRS = HERE, 27

    @classmethod
    def setUpClass(cls):
        cls.mbq = mbq = load("queue")  # a copy of its own: `use` changes the module
        mbq.use(cls.SAMPLE)
        cls.d = mbq.load()
        with open(mbq.QUEUE_MD, encoding="utf-8") as f:
            cls.text = f.read()

    def entries(self, kind):
        return [e for doc in self.d["repos"].values() for e in doc[kind]]

    def test_queue_md_is_what_the_script_makes_of_the_data(self):
        mbq = self.mbq
        self.assertEqual(mbq.main(["report", "--check", "--sample", self.SAMPLE]), 0)

    def test_every_pair_was_queued(self):
        mbq = self.mbq
        kept = [k for k, v in self.d["verdicts"].items() if v["cause"] == "two_changes"]
        self.assertEqual(len(kept), self.PAIRS)
        self.assertEqual(sorted(e["id"] for e in self.entries("real")), sorted(kept))
        for e in self.entries("real"):
            self.assertTrue(e.get("error") or [r["order"] for r in e["runs"]] == list(mbq.ORDERS), e["id"])
        self.assertEqual(len({e["id"] for e in self.entries("ordinary")}), 100)
        for repo, doc in self.d["repos"].items():
            want = mbq.collect.read_json(os.path.join(mbq.collect.DATA, mbq.slug(repo), "sample.json"))["merges"][:10]
            self.assertEqual([e["id"] for e in doc["ordinary"]], [m["merge"] for m in want])
            for e, m in zip(doc["ordinary"], want):
                if not e.get("error"):
                    self.assertEqual(e["heads"], [m["base"], m["head"]])

    def test_all_data_was_made_with_these_rules_and_one_yonk(self):
        mbq = self.mbq
        docs = self.d["repos"].values()
        self.assertEqual({d["config"] for d in docs}, {mbq.collect.config_hash()})
        self.assertEqual(len({d["yonk"] for d in docs}), 1)
        self.assertIn(next(iter(docs))["yonk"][:9], self.text)

    def test_every_ejection_has_one_judgement(self):
        mbq = self.mbq
        want = {(e["id"], mbq.order_name(o), x["pr"]): x for e in self.entries("real") for i, o in enumerate(mbq.ORDERS)
                for x in mbq.result_of(e, i).get("ejections", [])}
        self.assertEqual(set(self.d["real"]), set(want))
        for key, j in self.d["real"].items():
            with self.subTest(key):
                self.assertIsInstance(j["names_break"], bool)
                self.assertTrue(j["why"])
                if j["names_break"] and want[key]["by"] == "conflict":
                    self.assertIn(self.d["verdicts"][key[0]]["file"], want[key]["reason"].split(": ", 1)[1].split(", "))
        self.assertEqual(set(self.d["ordinary"]), {(e["id"], x["pr"]) for _, e, x in mbq.ordinary_ejections(self.d)})
        for j in self.d["ordinary"].values():
            self.assertIn(j["verdict"], ("right", "wrong", "unclear"))
            self.assertTrue(j["why"])

    def test_every_surprise_has_a_bead_or_says_what_to_file(self):
        self.assertTrue(self.d["surprises"])
        for s in self.d["surprises"]:
            self.assertTrue(s["what"] and s["where"])
            if "bead" in s:
                self.assertRegex(s["bead"], r"^yonk-")
            else:
                self.assertTrue(s["follow_up"])

    def head(self):
        """The text above the tables, on one line."""
        mbq = self.mbq
        return " ".join(self.text.split(mbq.tables.START)[0].split())

    def test_the_headline_has_the_numbers_of_the_tables(self):
        mbq = self.mbq
        head = self.head()
        pairs = self.entries("real")
        for i in range(len(mbq.ORDERS)):
            n = mbq.collections.Counter(mbq.real_result(self.d, e, i) for e in pairs)
            self.assertIn(f"{n['check'] + n['conflict']} of {len(pairs)} broken pairs", head)
            self.assertIn(f"{n['check']} by the check and {n['conflict']} by a conflict", head)
            self.assertIn(f"{n['other']} more pairs", head)
            self.assertIn(f"The other {n['landed']} land", head)
            self.assertEqual(n["error"], 0)
        ejections = [(e, x, self.d["ordinary"][e["id"], x["pr"]]["verdict"]) for _, e, x in mbq.ordinary_ejections(self.d)]
        wrong = sum(verdict == "wrong" for _, _, verdict in ejections)
        why = ", all for `both-edited` alone" if wrong else ""
        self.assertRegex(head, re.escape(f"Of {2 * len(self.entries('ordinary'))} ordinary pull requests, "
                                         f"the queue wrongly rejects {wrong}{why}") + "[.;]")
        for e, x, verdict in ejections:
            with self.subTest(e["id"], pr=x["pr"]):
                run = e["runs"][0]
                if verdict == "wrong":
                    self.assertTrue(mbq.soft(run, x))
                else:  # rightly rejected: git can't merge it either
                    self.assertEqual((verdict, x["by"]), ("right", "conflict"))
                    files = x["reason"].split(": ", 1)[1].split(", ")
                    self.assertLessEqual(set(files), set(run["git"]["conflicts"]))

    def test_the_tables_quote_nobody(self):
        mbq = self.mbq
        self.assertNotIn("@", self.text.split(mbq.tables.START)[1].split(mbq.tables.END)[0])


SECOND = os.path.join(HERE, "second")


class SecondSavedData(SavedData):
    """The same for the second sample, whose runs and prose are its own."""

    SAMPLE, PAIRS = SECOND, 25

    def test_the_headline_has_the_numbers_of_the_tables(self):
        mbq, head = self.mbq, self.head()
        pairs = self.entries("real")
        for i, name in enumerate(("As they landed", "The other way round")):
            n = mbq.collections.Counter(mbq.real_result(self.d, e, i) for e in pairs)
            self.assertIn(f"| {name} | {n['check'] + n['conflict']} of {len(pairs)} | {n['check']} | {n['conflict']} "
                          f"| {n['other']} | {n['landed']} | {n['error']} |", head)
        wrong = sum(j["verdict"] == "wrong" for j in self.d["ordinary"].values())
        self.assertIn(f"Of {2 * len(self.entries('ordinary'))} ordinary pull requests, "
                      f"the queue wrongly rejects {wrong}", head)

    def test_a_rejection_called_right_is_one_git_makes_too(self):
        mbq = self.mbq
        for _, e, x in mbq.ordinary_ejections(self.d):
            if self.d["ordinary"][e["id"], x["pr"]]["verdict"] == "right" and x["by"] == "conflict":
                with self.subTest(e["id"], pr=x["pr"]):
                    self.assertTrue(set(x["reason"].split(": ", 1)[1].split(", ")) & set(e["runs"][0]["git"]["conflicts"]))

    def test_every_surprise_has_a_bead_or_says_what_to_file(self):
        for s in self.d["surprises"]:  # there may be none
            self.assertTrue(s["what"] and s["where"] and (s.get("bead") or s.get("follow_up")))

    def test_every_pair_is_listed_with_its_outcome_in_each_order(self):
        mbq = self.mbq
        table = self.text.split("## Every real pair\n")[1].split("\n## ")[0]
        rows = [re.split(r"(?<!\\) \| ", line) for line in table.splitlines() if "/commit/" in line]
        self.assertEqual(len(rows), self.PAIRS)
        for (_, e), row in zip(mbq.rows_real(self.d), rows):
            v = self.d["verdicts"][e["id"]]
            self.assertIn(v["first"], row[1])
            self.assertIn(v["second"], row[2])
            self.assertEqual(row[4:6], [mbq.WORDS[mbq.real_result(self.d, e, i)] for i in (0, 1)])

    def test_the_whole_yonk_commit_is_named(self):
        [sha] = {d["yonk"] for d in self.d["repos"].values()}
        self.assertRegex(sha, "^[0-9a-f]{40}$")
        self.assertIn(sha, self.text)

    def test_the_pairs_that_checks_were_written_from_are_named(self):
        head = self.head()
        for name in ("FormContext", "authentication_test_utils", "is_quantized_kv_cache", "enable_prompt_embeds",
                     "chat_completions::convert", "rulestore.GroupDelta", "Store.GetFolders"):
            self.assertIn(f"`{name}`", head)


class Sample(unittest.TestCase):
    """`--sample` picks the directory; without it everything is the first sample."""

    def setUp(self):
        self.mbq = load("queue")
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.dir = t.name

    def report(self, *args):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            code = self.mbq.main(["report", "--check", *args])
        return code, err.getvalue()

    def assert_reads(self, root, pairs):
        mbq = self.mbq
        with open(os.path.join(root, "repos.toml"), "rb") as f:
            raw = f.read()
        self.assertEqual(mbq.collect.config_hash(), hashlib.sha256(raw).hexdigest())
        d = mbq.load()
        self.assertEqual(list(d["repos"]), [r["name"] for r in tomllib.loads(raw.decode())["repo"]])
        self.assertEqual(len(mbq.rows_real(d)), pairs)
        self.assertEqual(mbq.QUEUE_MD, os.path.join(root, "QUEUE.md"))

    def test_no_option_reads_the_first_sample_also_after_another(self):
        self.assertEqual(self.report(), (0, ""))
        self.assert_reads(HERE, 27)
        self.assertEqual(self.report("--sample", SECOND), (0, ""))
        self.assert_reads(SECOND, 25)
        self.assertEqual(self.report(), (0, ""))
        self.assert_reads(HERE, 27)

    def test_a_relative_directory_is_made_absolute(self):
        self.assertEqual(self.report("--sample", os.path.relpath(SECOND)), (0, ""))
        self.assert_reads(SECOND, 25)

    def test_a_stale_report_is_named(self):
        for name in ("data", "repos.toml", "queue-data"):
            os.symlink(os.path.join(SECOND, name), os.path.join(self.dir, name))
        path = os.path.join(self.dir, "QUEUE.md")
        with open(os.path.join(SECOND, "QUEUE.md"), encoding="utf-8") as f:
            text = f.read()
        with open(path, "w", encoding="utf-8") as f:
            f.write(text.replace("## Every real pair", "## Every pair"))
        code, err = self.report("--sample", self.dir)
        self.assertEqual(code, 1)
        self.assertIn(path, err)
        self.assertIn(f"report --sample {self.dir}", err)

    def test_a_directory_without_a_sample_is_refused(self):
        with self.assertRaisesRegex(SystemExit, "repos.toml is missing"):
            self.report("--sample", self.dir)

    def test_a_run_writes_under_the_chosen_sample_only(self):
        mbq, repo = self.mbq, "n8n-io/n8n"
        for name in ("data", "repos.toml"):
            os.symlink(os.path.join(SECOND, name), os.path.join(self.dir, name))
        with mock.patch.object(mbq.collect, "ensure_clone", return_value="clone"), \
                mock.patch.object(mbq, "queued", return_value={"error": "x", "runs": []}), \
                mock.patch.object(mbq.collect, "write_json", wraps=mbq.collect.write_json) as write, \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(mbq.main(["run", "--sample", self.dir, "--work", self.dir, "--only", repo,
                                       "--yonk", "y", "--yonk-commit", "c"]), 0)
        path = os.path.join(self.dir, "queue-data", mbq.slug(repo) + ".json")
        self.assertEqual({c.args[0] for c in write.call_args_list}, {path})
        doc = mbq.collect.read_json(path)
        self.assertEqual((len(doc["real"]), len(doc["ordinary"])), (1, 10))
        self.assertEqual(doc["config"], mbq.collect.config_hash())


class Results(unittest.TestCase):
    """How judged runs become table cells."""

    CHECK = {"event": "ejected", "pr": 2, "reason": "yonk check: 1 finding(s), first: `f` is gone"}
    LANDED = {"event": "landed", "prs": [1], "commit": "c", "base": "b"}

    def entry(self, *log, kind="broken-reference"):
        checks = [{"pr": 2, "then": {"status": "ok", "findings": [{"kind": kind}]}}]
        return {"id": "a", "runs": [{"order": [1, 2], "exits": [0], "left": [], "log": list(log), "checks": checks}]}

    def result(self, entry, names):
        return mbq.real_result({"real": {("a", "1-2", 2): {"names_break": names}}}, entry, 0)

    def test_only_a_finding_that_names_the_break_after_a_landing_counts(self):
        e = self.entry(self.LANDED, self.CHECK)
        self.assertEqual((self.result(e, True), self.result(e, False)), ("check", "other"))
        self.assertEqual(self.result(self.entry(self.CHECK, self.LANDED), True), "other")
        conflict = {**self.CHECK, "reason": "PR #2 conflicts with main + #2: a.py"}
        self.assertEqual(self.result(self.entry(self.LANDED, conflict), True), "conflict")
        self.assertEqual(self.result({"id": "a", "runs": [], "error": "x"}, True), "error")

    def test_a_finding_on_the_main_both_started_from_is_not_about_the_pair(self):
        e = self.entry(self.LANDED, self.CHECK)
        run, [x] = e["runs"][0], mbq.result_of(e, 0)["ejections"]
        for start, want in (({"findings": [], "conflicts": []}, False), ({"findings": [{}], "conflicts": []}, True),
                            ({"findings": [], "conflicts": ["a"]}, True)):
            run["checks"][0]["start"] = start
            self.assertEqual(mbq.without_pair(run, x), want)
        self.assertTrue(mbq.without_pair(run, {**x, "alone": True}))

    def test_the_check_without_a_queue_is_counted_by_what_it_says(self):
        def pair(sha, **now):
            return {"id": sha, "check_now": {"status": "ok", "findings": [], "conflicts": [], **now}}
        real = [pair("a", findings=[{"kind": "both-edited"}, {"kind": "broken-reference"}]),
                pair("b", conflicts=["x.py"]), pair("c", conflicts=["other.py"]), pair("d", findings=[{"kind": "both-edited"}]),
                {"id": "e", "error": "no clean replay"}, pair("f", status="error")]
        d = {"repos": {"r": {"real": real}}, "verdicts": {e["id"]: {"file": "x.py"} for e in real}}
        self.assertIn("in 1 pairs, the breaking file in conflict in 1, neither in 2, not run in 2.", mbq.check_alone(d))

    def test_both_edited_alone_is_counted_apart(self):
        for kind, want in (("both-edited", True), ("broken-reference", False)):
            e = self.entry(self.LANDED, self.CHECK, kind=kind)
            [x] = mbq.result_of(e, 0)["ejections"]
            self.assertEqual(mbq.soft(e["runs"][0], x), want)


if __name__ == "__main__":
    unittest.main()
