import contextlib
import datetime as dt
import io
import os
import re
import subprocess
import tempfile
import unittest
import unittest.mock
from pathlib import Path

import land_check
import shard

ROOT = Path(__file__).resolve().parents[2]


class Shard(unittest.TestCase):
    def test_the_parts_together_are_all_tests_once(self):
        listing = "     Running x\nb::two: test\na: test\nbench: benchmark\n\n3 tests, 1 benchmark\na: test\nsrc/lib.rs - f (line 3): test\n"
        tests = shard.names(listing)
        self.assertEqual(tests, ["a", "b::two", "src/lib.rs - f (line 3)"])
        parts = [shard.part(tests, f"{n}/2") for n in (1, 2)]
        self.assertEqual(sorted(sum(parts, [])), tests)
        for bad in ("0/2", "3/2"):
            with self.assertRaises(SystemExit):
                shard.part(tests, bad)

    def test_it_counts_what_ran(self):
        out = "test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured\ntest result: FAILED. 1 passed; 3 failed; 0 ignored;"
        self.assertEqual(shard.ran(out), 11)

    def test_landing_runs_every_part_on_the_rust_of_ci(self):
        flow, ci = ((ROOT / ".github/workflows" / f).read_text() for f in ("landing.yml", "ci.yml"))
        parts = re.search(r"part: \[(.*)\]", flow)[1].split(", ")
        self.assertEqual(parts, [f"{n}/{len(parts)}" for n in range(1, len(parts) + 1)])
        rust = set(re.findall(r"rust-toolchain@(\d\S*)", flow))
        self.assertEqual(rust, set(re.findall(r"rust-toolchain@(\d\S*)", ci)))
        self.assertEqual(len(rust), 1)
        self.assertIn(f"name: {land_check.CLEANUP}\n", flow)
        self.assertIn("name: passed\n    needs: [tests, lint, tools]\n", flow)


class GitHub:
    """Answers what land_check asks, from a list of states that a run goes through."""
    def __init__(self, states, runs=(), log="", line=()):
        self.states, self.runs, self.log, self.asked = list(states), list(runs), log, []
        self.line = list(line)   # older runs, newest first

    def __call__(self, path, method="GET", raw=False):
        self.asked.append((method, path))
        if method == "POST":
            return {}
        if raw:
            return self.log
        if "per_page=40" in path:
            return {"workflow_runs": self.runs}
        if "created=" in path:
            page = int(path.rpartition("=")[2])
            return {"workflow_runs": self.line[100 * page - 100:100 * page]}
        if "head_sha=" in path:
            self.now = self.states.pop(0) if len(self.states) > 1 else self.states[0]
            return None if self.now is None else {"workflow_runs": [{"id": 7, "status": self.now[0], "conclusion": self.now[1]}]}
        return {"jobs": [{"id": n, "name": name, "conclusion": end, "html_url": "url"} for n, (name, end) in enumerate(self.now[2])]}


class Land(unittest.TestCase):
    def setUp(self):
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        root = self.enterContext(tempfile.TemporaryDirectory())
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        names = {f"GIT_{who}_{what}": "t" for who in ("AUTHOR", "COMMITTER") for what in ("NAME", "EMAIL")}
        self.enterContext(unittest.mock.patch.dict(os.environ, {**names, "GIT_CONFIG_GLOBAL": "/dev/null"}))
        self.origin = f"{root}/origin.git"
        subprocess.run(["git", "init", "-q", "--bare", "-b", "main", self.origin], check=True)
        subprocess.run(["git", "init", "-q", "-b", "main", f"{root}/task"], check=True)
        os.chdir(f"{root}/task")
        land_check.git("remote", "add", "origin", self.origin)
        self.base = self.commit("a b c", "start")
        self.push("main")

    def commit(self, files, text):
        for name in files.split():
            Path(name).write_text(text)
        land_check.git("add", "-A")
        land_check.git("commit", "-q", "-m", text)
        return land_check.git("rev-parse", "HEAD")

    def push(self, branch):
        land_check.git("push", "-q", "origin", f"HEAD:refs/heads/{branch}")
        land_check.git("fetch", "-q", "origin")

    def landing(self, commit, *states, **more):
        self.time = 0.0
        def sleep(s):
            self.time += s
        self.api = GitHub(states or [None], **more)
        return land_check.Landing(commit, "task", "o/r", self.origin, api=self.api, sleep=sleep, clock=lambda: self.time)

    def test_it_pushes_the_commit_and_waits_for_passed(self):
        mine = self.commit("a", "mine")
        landing = self.landing(mine, None, ("queued", None, []), ("in_progress", None, [("tests 1/4", "success"), ("passed", None)]),
                               ("in_progress", None, [("tests 1/4", "success"), ("passed", "success"), (land_check.CLEANUP, None)]))
        self.assertIsNone(landing.check())
        self.assertEqual(land_check.git("ls-remote", self.origin, f"refs/heads/land/task-{mine[:8]}").split()[0], mine)

    def test_a_failure_names_the_tests_and_ends_the_run(self):
        log = "2027-01-01T00:00:00Z test a::b ... FAILED\n2027-01-01T00:00:00Z ---- a::b stdout ----\n2027-01-01T00:00:00Z left 1 right 2\n"
        landing = self.landing(self.commit("a", "mine"), ("in_progress", None, [("tests 1/4", "failure"), ("tests 2/4", None)]), log=log)
        why = landing.check()
        self.assertIn("tests 1/4: these tests fail: a::b\n", why)
        self.assertIn("left 1 right 2", why)
        self.assertIn(("POST", "repos/o/r/actions/runs/7/cancel"), self.api.asked)

    def test_no_answer_is_never_a_pass(self):
        mine = self.commit("a", "mine")
        for states, why in [([None], "no answer from GitHub"), ([("completed", "cancelled", [])], "cancelled"),
                            ([("completed", "success", [("tests 1/4", "success")])], "without an answer"),
                            ([("in_progress", None, [("tests 1/4", "success"), ("passed", "skipped")])], "no answer")]:
            self.assertIn(why, self.landing(mine, *states).check())

    def test_it_stops_when_main_moves_in_its_files_only(self):
        land_check.git("switch", "-q", "-c", "mine")
        mine = self.commit("a", "mine")
        land_check.git("switch", "-q", "main")
        self.commit("b", "a peer's")
        self.push("main")
        self.landing(mine).look()
        self.commit("a", "another peer's")
        self.push("main")
        with self.assertRaises(SystemExit) as end:
            self.landing(mine).look()
        self.assertEqual(end.exception.code, land_check.AGAIN)

    def test_of_those_that_start_together_the_oldest_goes_on(self):
        land_check.git("switch", "-q", "-c", "peer")
        peer = self.commit("a", "peer")
        self.push("land/peer")
        land_check.git("switch", "-q", "-c", "mine", self.base)
        mine = self.commit("a", "mine")
        running = ("in_progress", None, [("passed", None)]), ("in_progress", None, [("passed", "success")])
        for other, steps_back in ((6, True), (8, False)):
            with self.subTest(other):
                run = {"id": other, "head_branch": f"land/peer-{peer[:8]}", "head_sha": peer, "status": "in_progress", "conclusion": None}
                landing = self.landing(mine, *running, runs=[run])
                self.assertEqual(landing.check(), land_check.STEP_BACK if steps_back else None)
                self.assertEqual(("POST", "repos/o/r/actions/runs/7/cancel") in self.api.asked, steps_back)
                self.assertEqual(landing.branch, f"land/task-{mine[:8]}" + "r" * steps_back)

    def one_peer(self):
        """A change of a peer and one of this task to the same file, and a run of the peer's."""
        land_check.git("switch", "-q", "-c", "peer")
        peer = self.commit("a", "peer")
        self.push("land/peer")
        land_check.git("switch", "-q", "-c", "mine", self.base)
        def run(number, minutes=0, **more):
            began = (dt.datetime.now(dt.timezone.utc) - dt.timedelta(minutes=minutes)).strftime("%Y-%m-%dT%H:%M:%SZ")
            return {"id": number, "head_branch": f"land/peer-{peer[:8]}", "head_sha": peer, "status": "in_progress",
                    "conclusion": None, "created_at": began, "updated_at": began, **more}
        return self.commit("a", "mine"), run

    def test_of_those_that_start_together_the_one_that_waited_longest_goes_on(self):
        mine, run = self.one_peer()
        running = ("in_progress", None, [("passed", None)]), ("in_progress", None, [("passed", "success")])
        def old(number, task):
            return {"id": number, "head_branch": f"land/{task}-12345678r", "head_sha": "0" * 40, "status": "completed", "conclusion": "cancelled"}
        many = [old(n, "other") for n in range(5, 4 - 150, -1)]   # the first runs are on the second page
        # This run is number 7. The number of the peer's run says nothing once a task ran before.
        for name, other, line, steps_back in (
                ("mine waited longer", 6, [old(3, "peer"), old(2, "task")], False),
                ("the peer waited longer", 8, [old(3, "task"), old(2, "peer")], True),
                ("only mine ran before", 6, [old(2, "task")], False),
                ("only the peer ran before", 8, [old(2, "peer")], True),
                ("mine waited longer, far back", 6, [*many, old(-200, "peer"), old(-201, "task")], False),
                ("the peer waited longer, far back", 8, [*many, old(-200, "task"), old(-201, "peer")], True)):
            with self.subTest(name):
                landing = self.landing(mine, *running, runs=[run(other)], line=line)
                self.assertEqual(landing.check(), land_check.STEP_BACK if steps_back else None)

    def test_a_run_makes_way_for_one_that_waited_longer_and_starts_later(self):
        mine, run = self.one_peer()
        going = ("in_progress", None, [("passed", None)])
        landing = self.landing(mine, *[going] * 9, ("in_progress", None, [("passed", "success")]))
        sleep = landing.sleep
        def later(seconds):
            sleep(seconds)
            if self.time > 60:
                self.api.runs = [run(8), {**run(2), "status": "completed", "conclusion": "cancelled"}]
        landing.sleep = later
        self.assertEqual(landing.check(), land_check.STEP_BACK)
        self.assertEqual(landing.place(), 7)   # and it keeps its own place

    def test_one_that_waited_longest_takes_the_turn_of_a_young_run_only(self):
        mine, run = self.one_peer()
        mine_before = {**run(2), "head_branch": "land/task-12345678", "status": "completed", "conclusion": "cancelled"}
        peer_before = {**mine_before, "id": 1, "head_branch": "land/peer-12345678"}
        passed = {"status": "completed", "conclusion": "success"}
        for name, other, line, waits in (
                ("young", run(6, 1), [mine_before], False),
                ("well on its way", run(6, 10), [mine_before], True),
                ("stuck", run(6, 30), [mine_before], False),
                ("about to land", run(6, 1, **passed), [mine_before], True),
                ("young, and it waited longer", run(6, 1), [mine_before, peer_before], True),
                ("young, and mine has no place yet", run(6, 1), [], True)):
            with self.subTest(name):
                self.assertEqual(self.landing(mine, runs=[other], line=line).peer(), "peer" if waits else None)

    def test_the_line_is_read_again_when_github_did_not_answer(self):
        mine, run = self.one_peer()
        landing = self.landing(mine, runs=[run(6, 1)], line=[{**run(2), "head_branch": "land/task-12345678"}])
        answer = landing.api
        landing.api = lambda path, *more: None if "created=" in path else answer(path, *more)
        self.assertEqual(landing.peer(), "peer")
        landing.api = answer
        self.assertIsNone(landing.peer())

    def test_it_waits_for_a_peer_with_a_file_in_common(self):
        land_check.git("switch", "-q", "-c", "peer")
        peer = self.commit("a", "peer")
        self.push("land/peer")
        land_check.git("switch", "-q", "-c", "mine", self.base)
        mine = self.commit("a", "mine")
        def run(**more):
            return {"id": 6, "head_branch": f"land/peer-{peer[:8]}", "head_sha": peer, "status": "in_progress", "conclusion": None, "updated_at": "2027-01-01T00:00:00Z", **more}
        self.assertEqual(self.landing(mine, runs=[run()]).peer(), "peer")
        for other in (run(status="completed", conclusion="success"), run(head_branch="main"), run(head_branch="land/task-12345678")):
            self.assertIsNone(self.landing(mine, runs=[other]).peer())
        landing = self.landing(mine, runs=[run()])
        landing.wait()   # not for ever
        self.assertGreater(self.time, land_check.WAIT_MIN * 60)
        land_check.git("switch", "-q", "-c", "apart", self.base)
        self.assertIsNone(self.landing(self.commit("b", "apart"), runs=[run()]).peer())

    def test_a_change_that_passed_is_not_checked_in_full_again(self):
        land_check.git("switch", "-q", "-c", "mine")
        mine = self.commit("a", "mine")
        landing = self.landing(mine)
        self.assertFalse(landing.passed_before())
        landing.passed()
        for files, again in (("b", True), ("a", False)):
            land_check.git("switch", "-q", "main")
            self.commit(files, "peer " + files)
            land_check.git("switch", "-q", "-C", "next")
            self.commit("c" if files == "a" else "a", "mine")
            self.assertEqual(self.landing(land_check.git("rev-parse", "HEAD")).passed_before(), again, files)


if __name__ == "__main__":
    unittest.main()
