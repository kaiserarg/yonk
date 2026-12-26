"""`yonk check` ran on every merge the 19-repo run left out, and every finding
was read (bead yonk-dx4j1.1). Offline:
python3 -m unittest bench/runs/agent-prs-19-check-rest/test_check_rest.py"""

import json
import os
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import run_check as rc  # noqa: E402


class Results(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with open(rc.RESULTS, encoding="utf-8") as f:
            cls.doc = json.load(f)
        cls.merges = cls.doc["merges"]

    def test_the_merges_are_the_ones_left_out(self):
        got = [m["merge"] for m in self.merges]
        self.assertEqual(len(got), rc.COUNT)
        self.assertEqual({m["merge"]: m["solved_files"] for m in self.merges}, rc.solved_and_unchecked())
        self.assertEqual(got, [e["merge"] for e in rc.selected()])

    def test_the_build_is_recorded(self):
        self.assertRegex(self.doc["yonk_commit"], r"^[0-9a-f]{40}$")
        self.assertRegex(self.doc["yonk_sha256"], r"^[0-9a-f]{64}$")
        self.assertGreater(self.doc["limit_seconds"], 0)

    def test_every_merge_has_findings_or_says_why_not(self):
        for m in self.merges:
            self.assertIn(m["status"], rc.STATUSES)
            self.assertEqual("findings" in m, m["status"] == rc.CHECKED, m["merge"])
            if m["status"] == rc.CHECKED:
                self.assertEqual(m["now_conflicted"], sorted(set(m["solved_files"]) & set(m["conflicts"])))

    def test_every_finding_was_read(self):
        for m in self.merges:
            for f in m.get("findings", []):
                self.assertIn(f.get("verdict"), ("real", "false_alarm"), m["merge"])
                self.assertIsInstance(f.get("wrong_merge"), bool)
                self.assertGreater(len(f.get("reason", "")), 20)
                self.assertFalse(f["wrong_merge"] and f["verdict"] == "false_alarm")
                # The title of the bead to file. A true finding may have one too, for a gap it shows.
                if f["wrong_merge"]:
                    self.assertRegex(f.get("bead", ""), r"^\[P0\] ")
                elif f["verdict"] == "false_alarm" or "bead" in f:
                    self.assertRegex(f.get("bead", ""), r"^\[P2\] ")


class Runner(unittest.TestCase):
    def fake(self, body, limit=20):
        with tempfile.TemporaryDirectory() as t:
            yonk = os.path.join(t, "yonk")
            with open(yonk, "w", encoding="utf-8") as f:
                f.write("#!/bin/sh\n" + body)
            os.chmod(yonk, 0o755)
            return rc.run_yonk(yonk, t, ["a", "b"], limit)

    def test_a_slow_check_is_stopped_with_its_children(self):
        with tempfile.TemporaryDirectory() as t:
            pid = os.path.join(t, "pid")
            r = self.fake(f"sleep 60 &\necho $! > '{pid}'\nwait\n", limit=1)
            self.assertEqual(r["status"], rc.LIMIT)
            self.assertNotIn("findings", r)
            with open(pid, encoding="utf-8") as f:
                child = int(f.read())
        for _ in range(50):
            if not self.running(child):
                return
            time.sleep(0.1)
        self.fail("the child still runs")

    @staticmethod
    def running(pid):
        try:
            with open(f"/proc/{pid}/stat", encoding="utf-8") as f:
                return f.read().rsplit(")", 1)[1].split()[0] != "Z"  # not a zombie
        except FileNotFoundError:
            return False

    def test_a_failure_is_not_no_findings(self):
        for body in ("echo broken >&2; exit 1\n", "echo not json\n", "echo '{}'\n", "kill -9 $$\n"):
            r = self.fake(body)
            self.assertEqual(r["status"], rc.ERROR, body)
            self.assertNotIn("findings", r)
            self.assertTrue(r["error"])

    def test_findings_are_kept(self):
        doc = '{"files": 3, "conflicts": ["x"], "findings": [{"kind": "k"}], "clear": false}'
        r = self.fake(f"echo '{doc}'\nexit 2\n")
        self.assertEqual((r["status"], r["files"], r["conflicts"], r["findings"]),
                         (rc.CHECKED, 3, ["x"], [{"kind": "k"}]))


if __name__ == "__main__":
    unittest.main()
