"""Offline tests for check.py and thresholds.toml.

Run: python3 -m unittest discover -s bench/smoke
"""

from __future__ import annotations

import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import check  # noqa: E402

EXPRESS = "expressjs/express"
FALSE_CLEAN_COMMIT = "c319fe260ade0123456789abcdef0123456789ab"


def merge(commit="a" * 40, git=(), yonk=(), removed=(), caught=()):
    """A per-merge record; `caught` files (in `yonk`, not in `git`) are caught breaks."""
    git, yonk, caught = sorted(git), sorted(yonk), sorted(caught)
    return {
        "commit": commit,
        "git_conflicted_files": git,
        "yonk_conflicted_files": yonk,
        "conflicts_removed": len([f for f in git if f not in yonk]),
        "conflicts_added": len([f for f in yonk if f not in git and f not in caught]),
        "caught_breaks": len(caught),
        "caught_break_files": caught,
        "removed_vs_human": [{"path": p, "matches_human": False} for p in removed],
        "clean_diffs": [],
    }


def summary(merges, added=None):
    """A `yonk bench --json` document; `added` overrides the computed total."""
    return {
        "version": 1,
        "summary": {
            "merges": len(merges),
            "conflicts_removed": sum(m["conflicts_removed"] for m in merges),
            "conflicts_added": (
                sum(m["conflicts_added"] for m in merges) if added is None else added
            ),
            "caught_breaks": sum(m["caught_breaks"] for m in merges),
        },
        "merges": merges,
    }


THRESHOLDS = check.load_thresholds(check.DEFAULT_THRESHOLDS)


class CheckSummary(unittest.TestCase):
    def test_added_1_fails(self):
        doc = summary([merge(git=["a.js"], yonk=["a.js", "b.js"])])
        self.assertEqual(doc["summary"]["conflicts_added"], 1)
        failures = check.check_summary(EXPRESS, doc, THRESHOLDS)
        self.assertEqual(len(failures), 1)
        self.assertIn("1 conflicts added (max 0)", failures[0])
        self.assertIn("b.js", failures[0])

    def test_added_0_passes(self):
        doc = summary([merge(git=["a.js", "b.js"], yonk=["a.js"], removed=["b.js"])])
        self.assertEqual(check.check_summary(EXPRESS, doc, THRESHOLDS), [])

    def test_a_listed_false_clean_fails(self):
        doc = summary(
            [merge(FALSE_CLEAN_COMMIT, git=["lib/application.js"], removed=["lib/application.js"])]
        )
        self.assertEqual(doc["summary"]["conflicts_added"], 0)
        failures = check.check_summary(EXPRESS, doc, THRESHOLDS)
        self.assertEqual(len(failures), 1)
        self.assertIn("known false clean merge reappeared", failures[0])
        self.assertIn("c319fe260ade lib/application.js", failures[0])

    def test_the_false_clean_file_still_conflicting_passes(self):
        doc = summary(
            [merge(FALSE_CLEAN_COMMIT, git=["lib/application.js"], yonk=["lib/application.js"])]
        )
        self.assertEqual(check.check_summary(EXPRESS, doc, THRESHOLDS), [])

    def test_false_cleans_are_matched_per_repo_and_file(self):
        doc = summary(
            [merge(FALSE_CLEAN_COMMIT, git=["lib/other.js"], removed=["lib/other.js"])]
        )
        self.assertEqual(check.check_summary(EXPRESS, doc, THRESHOLDS), [])
        doc = summary(
            [merge(FALSE_CLEAN_COMMIT, git=["lib/application.js"], removed=["lib/application.js"])]
        )
        self.assertEqual(check.check_summary("pallets/flask", doc, THRESHOLDS), [])

    def test_a_caught_break_is_not_a_conflict_added(self):
        # express 8a5ecd3d8934: git merges lib/request.js cleanly into a call
        # to a `deprecate` whose require one side deleted; Yonk conflicts.
        doc = summary(
            [merge("8a5ecd3d8934" + "0" * 28, git=["a.js"], yonk=["a.js", "lib/request.js"],
                   caught=["lib/request.js"])]
        )
        self.assertEqual(doc["summary"]["conflicts_added"], 0)
        self.assertEqual(doc["summary"]["caught_breaks"], 1)
        self.assertEqual(check.check_summary(EXPRESS, doc, THRESHOLDS), [])
        self.assertEqual(check.caught_break_lines(doc), ["8a5ecd3d8934 lib/request.js"])

    def test_added_listing_leaves_out_caught_breaks(self):
        doc = summary([merge(git=[], yonk=["b.js", "c.js"], caught=["c.js"])])
        failures = check.check_summary(EXPRESS, doc, THRESHOLDS)
        self.assertEqual(len(failures), 1)
        self.assertIn("1 conflicts added (max 0)", failures[0])
        self.assertIn("b.js", failures[0])
        self.assertNotIn("c.js", failures[0])

    def test_max_caught_breaks_when_set(self):
        doc = summary([merge(git=[], yonk=["c.js", "d.js"], caught=["c.js", "d.js"])])
        limited = dict(THRESHOLDS, max_caught_breaks=1)
        failures = check.check_summary(EXPRESS, doc, limited)
        self.assertEqual(len(failures), 1)
        self.assertIn("2 caught breaks (max 1)", failures[0])
        self.assertIn("c.js, d.js", failures[0])
        self.assertEqual(check.check_summary(EXPRESS, doc, dict(THRESHOLDS, max_caught_breaks=2)), [])

    def test_a_document_without_caught_breaks_counts_0(self):
        doc = summary([merge(git=["a.js"], yonk=["a.js"])])
        del doc["summary"]["caught_breaks"]
        for m in doc["merges"]:
            del m["caught_breaks"], m["caught_break_files"]
        self.assertEqual(check.check_summary(EXPRESS, doc, THRESHOLDS), [])
        self.assertEqual(check.caught_breaks(EXPRESS, doc), 0)
        doc["summary"]["caught_breaks"] = "1"
        with self.assertRaises(check.BadInput):
            check.check_summary(EXPRESS, doc, THRESHOLDS)

    def test_a_document_without_summary_is_bad_input(self):
        with self.assertRaises(check.BadInput):
            check.check_summary(EXPRESS, {"merges": []}, THRESHOLDS)


class Main(unittest.TestCase):
    def run_main(self, docs):
        with tempfile.TemporaryDirectory() as tmp:
            args = []
            for i, (repo, doc) in enumerate(docs):
                p = Path(tmp) / f"{i}.json"
                p.write_text(json.dumps(doc))
                args.append(f"{repo}={p}")
            out = io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
                code = check.main(args)
            return code, out.getvalue()

    def test_exit_codes(self):
        ok = summary([merge()])
        bad = summary([merge(git=[], yonk=["x.js"])])
        self.assertEqual(self.run_main([(EXPRESS, ok)])[0], 0)
        code, out = self.run_main([(EXPRESS, ok), ("pallets/flask", bad)])
        self.assertEqual(code, 1)
        self.assertIn("FAIL pallets/flask", out)
        self.assertIn("ok   expressjs/express", out)

    def test_ok_line_reports_caught_breaks(self):
        doc = summary([merge("8a5ecd3d8934" + "0" * 28, yonk=["lib/request.js"],
                             caught=["lib/request.js"])])
        code, out = self.run_main([(EXPRESS, doc)])
        self.assertEqual(code, 0)
        self.assertIn("0 added, 1 caught breaks", out)
        self.assertIn("caught break: 8a5ecd3d8934 lib/request.js", out)

    def test_bad_arguments_exit_2(self):
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(check.main([]), 2)
            self.assertEqual(check.main(["no-equals-sign"]), 2)
            self.assertEqual(check.main([f"{EXPRESS}=/nonexistent/x.json"]), 2)


class Thresholds(unittest.TestCase):
    def test_committed_thresholds_pin_repos_and_forbid_added(self):
        self.assertEqual(THRESHOLDS["max_added"], 0)
        self.assertGreaterEqual(len(THRESHOLDS["repo"]), 2)
        for r in THRESHOLDS["repo"]:
            self.assertRegex(r["head"], r"^[0-9a-f]{40}$", r["name"])
            self.assertLessEqual(r["limit"], 50)
        self.assertTrue(
            any(f["repo"] == EXPRESS for f in THRESHOLDS["false_clean"])
        )

    def test_repos_listing_is_tab_separated(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(check.main(["--repos"]), 0)
        lines = out.getvalue().splitlines()
        self.assertEqual(len(lines), len(THRESHOLDS["repo"]))
        self.assertEqual(lines[0].split("\t")[0], EXPRESS)

    def test_malformed_thresholds_are_bad_input(self):
        with tempfile.TemporaryDirectory() as tmp:
            for text in [
                "max_added = -1",
                "",
                "max_added = 0\n[[false_clean]]\nrepo = 'x'\n",
                "max_added = 0\nmax_caught_breaks = -1\n",
            ]:
                p = Path(tmp) / "t.toml"
                p.write_text(text)
                with self.assertRaises(check.BadInput, msg=text):
                    check.load_thresholds(p)


if __name__ == "__main__":
    unittest.main()
