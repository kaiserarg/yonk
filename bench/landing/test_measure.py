"""Offline tests for measure.py. Expected values are worked out by hand.

Run: python3 -m unittest discover -s bench/landing -v
"""

from __future__ import annotations

import contextlib
import copy
import io
import json
import sys
import tempfile
import unittest
import urllib.parse
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import measure  # noqa: E402

HISTORY = HERE / "fixtures" / "history.json"
BASELINE = HERE / "baseline-yonk.json"
CI = ".github/workflows/ci.yml"
LINT = ".github/workflows/lint.yml"
MIN, HOUR = 60, 3600


def history() -> dict:
    return json.loads(HISTORY.read_text())


def at(hour: int, minute: int = 0) -> str:
    return f"2026-01-01T{hour:02d}:{minute:02d}:00Z"


def period(runs=(), prs=(), jobs=None, attempts=None, workflows=(CI,), sample=()) -> dict:
    """A one-day history of o/r, read at the end of the day."""
    return {"schema": 1, "repo": "o/r", "default_branch": "main", "since": at(0), "until": "2026-01-02T00:00:00Z",
            "fetched_at": "2026-01-02T00:00:00Z", "workflows": list(workflows), "sample": list(sample),
            "runs": list(runs), "attempts": attempts or {}, "jobs": jobs or {}, "prs": list(prs)}


def push(i: int, sha: str, created: str, ended: str, conclusion: str | None, path=CI, attempt=1) -> dict:
    return {"id": i, "path": path, "event": "push", "repo": "o/r", "branch": "main", "sha": sha,
            "created_at": created, "updated_at": ended, "attempt": attempt, "conclusion": conclusion}


def job(conclusion: str, notes=(), attempt=1, runner=True, steps=3) -> dict:
    return {"name": "test", "attempt": attempt, "conclusion": conclusion, "started_at": at(1),
            "completed_at": at(2), "runner": runner, "steps": steps, "annotations": list(notes)}


def merged(n: int) -> dict:
    return {"number": n, "created_at": at(1), "merged_at": at(2), "repo": "o/r", "branch": f"f{n}", "ready": []}


def run_main(*argv: str, get=None) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = measure.main(list(argv), get=get)
    return code, out.getvalue(), err.getvalue()


def no_network():
    return mock.patch("urllib.request.urlopen", side_effect=AssertionError("network used"))


class Numbers(unittest.TestCase):
    """Each number of the report, on the saved history."""

    @classmethod
    def setUpClass(cls):
        cls.m = measure.compute(history())

    def test_period(self):
        self.assertEqual((self.m["days"], self.m["merged_prs"], self.m["merged_per_day"]), (10, 10, 1.0))

    def test_main_red_from_tests(self):
        t = self.m["main"]["tests"]
        self.assertEqual(self.m["main"]["commits"], 13)
        # c02 took 60 min, c04 20 min (rerun), c11 30 min (one disk job, one test job); c13 never recovered.
        self.assertEqual((t["commits"], t["recovered"], t["median"], t["longest"]), (4, 3, 30 * MIN, 60 * MIN))
        self.assertAlmostEqual(t["share"], 4 / 13)

    def test_red_main_that_never_recovers(self):
        still = self.m["main"]["tests"]["still_red"]
        self.assertEqual([r["sha"][:3] for r in still], ["c13"])
        # From the first failure, 9 Jan 10:10, to the read, 12 Jan 00:00.
        self.assertEqual((still[0]["red_at"], still[0]["still_red"]), ("2026-01-09T10:10:00Z", 61 * HOUR + 50 * MIN))
        self.assertIn("still red after 2d 13h: c130000000 (failing tests", measure.report(self.m))

    def test_runner_is_counted_apart(self):
        r = self.m["main"]["runner"]
        self.assertEqual((r["commits"], r["machine"], r["replaced"], r["cancelled"]), (4, 2, 1, 1))
        # 9, 60, 120 and 245 minutes
        self.assertEqual((r["median"], r["longest"], r["still_red"]), (90 * MIN, 245 * MIN, []))

    def test_ci_per_merged_pr(self):
        a, own = self.m["ci_all"], self.m["ci_own"]
        # 13 on main + 8 for PRs, the nightly left out; sampled runs took 15, 10 and 5 minutes.
        self.assertEqual((a["runs"], a["runs_per_pr"], a["sampled"]), (21, 2.1, 3))
        self.assertAlmostEqual(a["minutes_per_pr"], 21.0)
        # PR 1 has 3 + 1 queue run, PR 2 has 2. Not theirs: a fork's branch of the same name, a run
        # after the merge. PR 3 was opened before the period, so 9 PRs.
        self.assertEqual((own["runs"], own["prs"], own["sampled"]), (6, 9, 2))
        self.assertAlmostEqual(own["minutes_per_pr"], 5.0)

    def test_wait(self):
        # 10, 20 ... 100 minutes; PR 10 was a draft, made ready twice before the merge.
        self.assertEqual(self.m["wait"], {"median": 55 * MIN, "p90": 90 * MIN})

    def test_flaky(self):
        # c04 passed on its rerun and c13 failed again; the rerun of a cancelled run is not counted.
        self.assertEqual(self.m["flaky"], {"reruns": 2, "passed": 1, "share": 0.5})

    def test_p90_is_nearest_rank(self):
        for n, want in ((1, 1), (9, 9), (10, 9), (11, 10), (20, 18), (100, 90)):
            self.assertEqual(measure.p90(list(range(n, 0, -1))), want, n)
        self.assertIsNone(measure.p90([]))


class MainRed(unittest.TestCase):
    def health(self, runs, **kw):
        return measure.compute(period(runs, **kw))["main"]

    def test_two_required_workflows_must_both_pass(self):
        runs = [push(1, "a", at(1), at(2), "failure"), push(2, "a", at(1), at(2), "success", LINT),
                push(3, "b", at(3), at(4), "success"), push(4, "b", at(3), at(4), "failure", LINT),
                push(5, "c", at(5), at(6), "success"), push(6, "c", at(5), at(7), "success", LINT)]
        t = self.health(runs, workflows=[CI, LINT])["tests"]
        self.assertEqual((t["commits"], t["median"], t["longest"]), (2, 4 * HOUR, 5 * HOUR))
        self.assertEqual(len(self.health(runs[:4], workflows=[CI, LINT])["tests"]["still_red"]), 2)

    def test_an_older_green_is_not_a_recovery(self):
        runs = [push(1, "a", at(1), at(5), "success"), push(2, "b", at(2), at(3), "failure")]
        self.assertEqual(len(self.health(runs)["tests"]["still_red"]), 1)

    def test_a_newer_commit_already_green_is_no_wait(self):
        runs = [push(1, "a", at(1), at(5), "failure"), push(2, "b", at(2), at(3), "success")]
        self.assertEqual(self.health(runs)["tests"]["median"], 0)

    def test_recovery_after_the_period_is_seen(self):
        data = period([push(1, "a", at(22), at(23), "failure"),
                       push(2, "b", "2026-01-02T01:00:00Z", "2026-01-02T02:00:00Z", "success")])
        data["fetched_at"] = "2026-01-03T00:00:00Z"
        main = measure.compute(data)["main"]
        self.assertEqual((main["commits"], main["tests"]["median"]), (1, 3 * HOUR))

    def test_unfinished_skipped_and_other_runs_are_ignored(self):
        runs = [push(1, "a", at(1), at(2), None), push(2, "b", at(1), at(2), "skipped"),
                push(3, "c", at(1), at(2), "failure", ".github/workflows/docs.yml"),
                {**push(4, "d", at(1), at(2), "failure"), "branch": "f"}]
        self.assertEqual(self.health(runs)["commits"], 0)

    def test_cause(self):
        exit1 = "Process completed with exit code 1."
        disk, lost = "No space left on device", "The self-hosted runner lost communication with the server."
        cases = [
            ("failure", [job("failure", [exit1])], "tests"),
            ("failure", [], "tests"),  # no evidence
            ("failure", [job("failure", [disk])], "machine"),
            ("failure", [job("failure", [lost]), job("cancelled")], "machine"),
            ("failure", [job("failure", ["The runner has received a shutdown signal."])], "machine"),
            ("failure", [job("failure", ["The job was not acquired by Runner of type hosted"])], "machine"),
            ("failure", [job("failure", runner=False, steps=0)], "machine"),
            ("failure", [job("failure", [disk]), job("failure", [exit1])], "tests"),
            ("failure", [job("failure", [disk], attempt=2)], "tests"),  # another attempt's job
            ("startup_failure", [], "machine"),
            ("timed_out", [job("timed_out")], "tests"),
            ("cancelled", [job("cancelled", ["The operation was canceled."])], "cancelled"),
            ("cancelled", [], "cancelled"),
            # The tests had failed before a newer push cancelled the rest.
            ("cancelled", [job("failure", [exit1]), job("cancelled")], "tests"),
            ("cancelled", [job("cancelled", ["The job has exceeded the maximum execution time of 1h0m0s"])], "tests"),
        ]
        for conclusion, jobs, want in cases:
            with self.subTest(conclusion=conclusion, jobs=jobs):
                self.assertEqual(measure.cause({"attempt": 1, "conclusion": conclusion}, jobs), want)

    def test_cancelled_rerun_after_a_pass_is_not_red(self):
        runs = [push(1, "a", at(1), at(4), "cancelled", attempt=2)]
        first = {"1": [{"attempt": 1, "conclusion": "success", "updated_at": at(2)}]}
        main = self.health(runs, attempts=first)
        self.assertEqual((main["commits"], main["runner"]["commits"]), (1, 0))


class EmptyAndSmall(unittest.TestCase):
    def test_empty_period(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "empty.json"
            measure.save(period(), path)
            code, out, _ = run_main("--from", str(path))
        self.assertEqual(code, 0)
        self.assertIn("1.0 days, 0 merged PRs\ntoo few to compare\n", out)
        values = dict(measure.rows(measure.compute(period())))
        counts = {"days": "1.0", "merged PRs": "0", "merged PRs per day": "0.0",
                  "main commits, required run ended": "0", "  runs, and how many were timed": "0, 0",
                  "  PRs opened and merged in the period": "0", "reruns after a failure": "0"}
        for label, value in values.items():
            with self.subTest(label):
                self.assertEqual(value, counts.get(label, "n/a"))

    def test_too_few_below_twenty(self):
        for n, few in ((19, True), (20, False)):
            m = measure.compute(period(prs=[merged(i) for i in range(n)]))
            self.assertEqual("too few to compare" in measure.report(m), few, n)

    def test_compare(self):
        big = measure.compute(period(prs=[merged(i) for i in range(20)]))
        small = measure.compute(period(prs=[merged(1)], workflows=[LINT]))
        self.assertNotIn("too few", measure.compare(big, big))
        self.assertNotIn("warning", measure.compare(big, big))
        for a, b in ((big, small), (small, big)):
            out = measure.compare(a, b)
            self.assertIn("too few to compare", out)
            self.assertIn("different workflows", out)
            self.assertRegex(out, r"merged PRs +(20 +1|1 +20)\n")
        self.assertIn("different repos", measure.compare(big, {**big, "repo": "o/other"}))


class Offline(unittest.TestCase):
    def test_from_and_compare_use_no_network(self):
        with no_network():
            code, out, _ = run_main("--from", str(HISTORY))
            self.assertEqual(code, 0)
            self.assertTrue(out.startswith("10.0 days, 10 merged PRs\ntoo few to compare\n"), out)
            code, out, _ = run_main("--compare", str(HISTORY), str(BASELINE))
            self.assertEqual(code, 0)
            self.assertIn("ready to merged, median", out)

    def test_baseline_reproduces_the_readme(self):
        with no_network():
            _, out, _ = run_main("--from", str(BASELINE))
        self.assertIn(f"```text\n{out}```", (HERE / "README.md").read_text())

    def test_readme_says_the_baseline_is_from_the_old_repository(self):
        # This repository was made on this day and has no pull requests: nothing here landed through a queue.
        made = "2026-12-29T03:07:35Z"
        self.assertLess(json.loads(BASELINE.read_text())["until"], made)
        readme = (HERE / "README.md").read_text()
        intro = " ".join(readme.split("## Baseline: kaiserarg/yonk", 1)[1].split("```text", 1)[0].split())
        self.assertIn("from an earlier repository of the same name. This one was made on December 29, 2026", intro)
        self.assertNotIn("yonk queue", intro)
        # Reading that period from GitHub again would find nothing.
        self.assertNotIn("--repo kaiserarg/yonk", readme)

    def test_bad_files_and_arguments(self):
        with tempfile.TemporaryDirectory() as d:
            for text in ("", "[]", '{"schema": 99}'):
                p = Path(d) / "bad.json"
                p.write_text(text)
                code, _, err = run_main("--from", str(p))
                self.assertEqual(code, 1)
                self.assertIn("bad.json", err)
        for argv in (["--repo", "o/r"], ["--repo", "nope", "--since", "2026-01-01"],
                     ["--repo", "o/r", "--since", "soon"], []):
            with self.subTest(argv), self.assertRaises(SystemExit):
                run_main(*argv)


class FakeGitHub:
    """Just enough of the REST API, with GitHub's limit of 1,000 runs a query."""

    def __init__(self, runs=(), pulls=(), jobs=None, attempts=None, timelines=None, notes=None):
        self.runs, self.pulls = list(runs), list(pulls)
        self.jobs, self.attempts = jobs or {}, attempts or {}
        self.timelines, self.notes = timelines or {}, notes or {}

    def __call__(self, path: str):
        url = urllib.parse.urlparse(path)
        p = dict(urllib.parse.parse_qsl(url.query))
        page, size = int(p.get("page", 1)), int(p.get("per_page", 30))

        def cut(items):
            return items[(page - 1) * size:page * size]

        tail = url.path.removeprefix("/repos/o/r").strip("/").split("/")
        match tail:
            case [""]:
                return {"default_branch": "main"}
            case ["actions", "workflows"]:
                return {"workflows": cut([{"path": CI}, {"path": LINT}])}
            case ["actions", "runs"] | ["actions", "workflows", _, "runs"]:
                a, b = map(measure.ts, p["created"].split(".."))
                hits = [r for r in self.runs if a <= measure.ts(r["created_at"]) <= b
                        and (len(tail) == 2 or r["path"].endswith("/" + tail[2]))
                        and p.get("branch", r["head_branch"]) == r["head_branch"]
                        and p.get("event", r["event"]) == r["event"]]
                return {"total_count": len(hits), "workflow_runs": cut(hits[:1000])}
            case ["actions", "runs", i, "attempts", k]:
                return self.attempts[int(i), int(k)]
            case ["actions", "runs", i, "jobs"]:
                assert p["filter"] == "all"
                return {"jobs": cut(self.jobs.get(int(i), []))}
            case ["check-runs", i, "annotations"]:
                return cut(self.notes.get(int(i), []))
            case ["pulls"]:
                return cut(self.pulls)
            case ["issues", n, "timeline"]:
                return cut(self.timelines.get(int(n), []))
        raise AssertionError(f"unexpected call {path}")


def api_run(i: int, created: str, conclusion="success", event="push", branch="main", attempt=1, path=CI) -> dict:
    return {"id": i, "path": path, "event": event, "head_branch": branch, "head_sha": f"s{i}",
            "head_repository": {"full_name": "o/r"}, "created_at": created, "updated_at": created,
            "run_attempt": attempt, "conclusion": conclusion}


def api_job(i: int, conclusion: str, attempt=1) -> dict:
    return {"id": i, "name": "test", "run_attempt": attempt, "conclusion": conclusion, "started_at": at(1),
            "completed_at": at(2), "runner_id": 7, "steps": [{}, {}]}


def api_pull(n: int, merged_at: str | None, updated_at: str, base="main") -> dict:
    return {"number": n, "created_at": at(0), "merged_at": merged_at, "updated_at": updated_at,
            "base": {"ref": base}, "head": {"ref": f"f{n}", "repo": {"full_name": "o/r"}}}


class Fetch(unittest.TestCase):
    DAY = (measure.ts(at(0)), measure.ts("2026-01-02T00:00:00Z"))
    NOW = measure.ts("2026-01-03T00:00:00Z")

    def fetch(self, api, workflows=("ci.yml",), **kw) -> dict:
        with contextlib.redirect_stderr(io.StringIO()):
            return measure.fetch("o/r", *self.DAY, list(workflows), api, now=self.NOW, **kw)

    def test_full_window_is_split_without_loss_or_duplicates(self):
        runs = [api_run(i, measure.iso(self.DAY[0] + i * 7)) for i in range(2500)]
        got = measure.fetch_runs(FakeGitHub(runs), "/repos/o/r/actions/runs", self.DAY[0], self.DAY[1] - 1)
        self.assertEqual(sorted(r["id"] for r in got), list(range(2500)))

    def test_full_second_fails(self):
        api = FakeGitHub([api_run(i, at(3)) for i in range(1000)])
        with self.assertRaisesRegex(measure.MeasureError, "1000 runs"):
            measure.fetch_runs(api, "/repos/o/r/actions/runs", *self.DAY)

    def test_short_answer_fails(self):
        def short(path):
            return {"total_count": 5, "workflow_runs": [api_run(1, at(1))]}
        with self.assertRaisesRegex(measure.MeasureError, "1 of 5"):
            measure.fetch_runs(short, "/repos/o/r/actions/runs", *self.DAY)

    def test_history_is_complete_and_small(self):
        api = FakeGitHub(
            runs=[api_run(1, at(1), "failure", attempt=2), api_run(2, at(3), event="pull_request", branch="f1"),
                  api_run(3, "2026-01-02T05:00:00Z"), api_run(4, "2026-01-02T05:00:00Z", path=LINT)],
            attempts={(1, 1): {"run_attempt": 1, "conclusion": "failure", "updated_at": at(1)}},
            jobs={1: [api_job(10, "failure"), api_job(11, "failure", 2)], 2: [api_job(12, "failure")]},
            notes={10: [{"message": "No space left on device"}], 11: [{"message": None}]},
            pulls=[api_pull(1, at(4), "2026-01-02T09:00:00Z"), api_pull(2, None, at(9)),
                   api_pull(3, at(5), at(5), base="release"),
                   api_pull(4, "2025-12-31T23:00:00Z", "2025-12-31T23:00:00Z")],
            timelines={1: [{"event": "labeled", "created_at": at(1)},
                           {"event": "ready_for_review", "created_at": at(2)}]})
        data = self.fetch(api)
        # Run 3 comes after the period and is kept as a possible recovery; run 4 is not required.
        self.assertEqual([r["id"] for r in data["runs"]], [1, 2, 3])
        self.assertEqual([(p["number"], p["ready"]) for p in data["prs"]], [(1, [at(2)])])
        self.assertEqual([j["annotations"] for j in data["jobs"]["1"]], [["No space left on device"], [""]])
        self.assertNotIn("annotations", data["jobs"]["2"][0])  # only main's jobs need a cause
        m = measure.compute(data)
        # Attempt 1 ran out of disk, attempt 2 failed unexplained: tests. Run 3 ends it.
        self.assertEqual((m["main"]["tests"]["commits"], m["main"]["tests"]["still_red"]), (1, []))
        self.assertEqual((m["ci_all"]["runs"], m["ci_own"]["runs"], m["wait"]["median"]), (2, 1, 2 * HOUR))

    def test_pull_that_moves_to_the_front_while_paging_is_found(self):
        old = [api_pull(n, at(4), at(5)) for n in range(1, 151)]
        api = FakeGitHub(pulls=old)
        moved = []

        def get(path):
            res = api(path)
            if path.startswith("/repos/o/r/pulls") and not moved:  # after page 1, PR 150 is commented on
                moved.append(api.pulls.pop())
                api.pulls.insert(0, {**moved[0], "updated_at": measure.iso(self.NOW + 5)})
            return res
        self.assertEqual(len(self.fetch(get)["prs"]), 150)

    def test_unknown_workflow_lists_the_ones_seen(self):
        with self.assertRaisesRegex(measure.MeasureError, "nope.yml.*ci.yml.*lint.yml"):
            self.fetch(FakeGitHub(), workflows=["ci.yml", "nope.yml"])

    def test_sample_is_even_and_bounded(self):
        runs = [api_run(i, at(1)) for i in range(10)]
        self.assertEqual(measure.sample_ids(runs, 5), [0, 2, 4, 6, 8])
        self.assertEqual(len(measure.sample_ids(runs, 99)), 10)
        self.assertEqual(measure.sample_ids(runs, 0), [])
        self.assertEqual(measure.sample_ids([api_run(1, at(1), None), api_run(2, at(1), event="schedule")], 5), [])

    def test_cli_saves_then_reports_from_the_file(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.dict("os.environ", {"GH_TOKEN": "s3cret"}):
            path = Path(d) / "h.json"
            code, out, err = run_main("--repo", "o/r", "--since", "2026-01-01", "--until", "2026-01-02",
                                      "--out", str(path), get=FakeGitHub([api_run(1, at(1))]))
            self.assertEqual(code, 0, err)
            self.assertEqual([p.name for p in Path(d).iterdir()], ["h.json"])
            self.assertNotIn("s3cret", path.read_text() + out + err)
            self.assertEqual(run_main("--from", str(path))[1], out)


if __name__ == "__main__":
    unittest.main()
