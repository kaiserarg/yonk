"""The /proc sampler, and the litellm run it measured as docs/BENCHMARK.md
publishes it (bead yonk-zpiqo). Offline: python3 -m unittest discover -s bench/runs"""

import glob
import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import peak_memory  # noqa: E402

MB = 1024  # in kB
ROOT = os.path.dirname(os.path.dirname(HERE))
(RUN,) = glob.glob(os.path.join(HERE, "*-litellm-memory"))
HOLD = "x = bytearray(b'x' * (100 << 20)); import time; time.sleep(0.6)"


@unittest.skipUnless(sys.platform == "linux", "reads /proc")
class SamplerTest(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.dir = t.name
        # `yonk bench ARGS` is python running the file `bench` in the current
        # directory, so argv is a real bench's. ARGS[0] is the code it runs.
        os.symlink(os.path.realpath(sys.executable), os.path.join(self.dir, "yonk"))
        with open(os.path.join(self.dir, "bench"), "w") as f:
            f.write("import sys\nexec(sys.argv[1])\n")

    def sample(self, *cmd):
        out = os.path.join(self.dir, "out.json")
        p = subprocess.run([sys.executable, "-I", os.path.join(HERE, "peak_memory.py"), "--out", out,
                            "--interval", "0.05", "--", *cmd], cwd=self.dir)
        with open(out) as f:
            doc = json.load(f)
        self.assertEqual(doc["exit_code"], p.returncode)
        return doc

    def test_own_memory_is_in_both_peaks(self):
        (r,) = self.sample("./yonk", "bench", HOLD)["processes"]
        self.assertGreaterEqual(r["peak_rss_kb"], 100 * MB)
        self.assertGreaterEqual(r["peak_tree_rss_kb"], 100 * MB)
        self.assertEqual(r["cwd"], os.path.realpath(self.dir))
        self.assertGreater(r["seconds"], 0.3)

    def test_a_grandchilds_memory_is_in_the_tree_peak_only(self):
        inner = f"import subprocess, sys; subprocess.run([sys.executable, '-c', {HOLD!r}])"
        code = f"import subprocess, sys; subprocess.run([sys.executable, '-c', {inner!r}])"
        (r,) = self.sample("./yonk", "bench", code)["processes"]
        self.assertLess(r["peak_rss_kb"], 60 * MB)
        self.assertGreaterEqual(r["peak_tree_rss_kb"], 100 * MB)

    def test_two_benches_in_sequence_are_two_records(self):
        nap = "import time; time.sleep(0.4)"
        script = f'./yonk bench "{nap}" --why; ./yonk bench "{nap}" --driver "\'/opt/weave-driver\' %O %A %B"'
        self.assertEqual([r["tool"] for r in self.sample("bash", "-c", script)["processes"]], ["yonk", "weave"])

    def test_a_nested_bench_has_no_record(self):
        code = "import subprocess; subprocess.run(['./yonk', 'bench', 'import time; time.sleep(0.4)'])"
        (r,) = self.sample("./yonk", "bench", code)["processes"]
        self.assertEqual(r["argv"], ["./yonk", "bench", code])

    def test_a_failing_command_keeps_its_exit_code(self):
        doc = self.sample("bash", "-c", './yonk bench "import time; time.sleep(0.4)"; exit 7')
        self.assertEqual((doc["exit_code"], len(doc["processes"])), (7, 1))
        doc = self.sample("bash", "-c", "kill -KILL $$")
        self.assertEqual((doc["exit_code"], doc["processes"]), (128 + signal.SIGKILL, []))

    def test_stat_with_parentheses_in_the_name(self):
        line = b"12 (a b) (c) S 7 " + b" ".join(b"%d" % n for n in range(5, 23)) + b" 99\n"
        self.assertEqual(peak_memory.parse_stat(line), (7, 22))

    def test_a_process_that_is_gone_has_no_memory(self):
        p = subprocess.Popen(["true"])
        os.waitid(os.P_PID, p.pid, os.WEXITED | os.WNOWAIT)  # a zombie: no VmHWM
        self.assertIsNone(peak_memory.memory(p.pid))
        p.wait()
        self.assertIsNone(peak_memory.memory(p.pid))


class PublishedRunTest(unittest.TestCase):
    """The rerun of BerriAI/litellm: every number of the write-up's table is the committed data's."""

    # slug -> (the table's name for it, merges replayed, files git conflicts on)
    REPOS = {"BerriAI-litellm": ("landed merges", 18, 0), "BerriAI-litellm-pairs": ("pairs", 80, 32)}
    TOOLS = {"yonk": ("Yonk", ""), "weave": ("weave 0.7.1", "@weave")}

    def load(self, name):
        with open(os.path.join(RUN, name), encoding="utf-8") as f:
            return json.load(f)

    def test_all_four_steps_ran_and_replayed_every_entry(self):
        for slug, (_, merges, conflicts) in self.REPOS.items():
            peak = self.load(slug + ".peak.json")
            self.assertEqual(peak["exit_code"], 0)
            self.assertEqual([p["tool"] for p in peak["processes"]], list(self.TOOLS))
            for tool, (_, suffix) in self.TOOLS.items():
                with self.subTest(slug=slug, tool=tool):
                    # run.sh exits 0 after a failed bench; only the meta file tells.
                    self.assertEqual(self.load(slug + suffix + ".meta.json")["status"], "ok")
                    bench = self.load(slug + suffix + ".bench.json")
                    s = bench["summary"]
                    self.assertEqual((s["merges"], s["skipped"], s["git_conflicts"]), (merges, 0, conflicts))
                    self.assertEqual(len(bench["merges"]), merges)

    def test_the_published_table_is_the_run(self):
        with open(os.path.join(ROOT, "docs", "BENCHMARK.md"), encoding="utf-8") as f:
            (doc,) = [s for s in re.split(r"(?m)^## ", f.read()) if "bead yonk-zpiqo" in s.split("\n")[0]]
        want = []
        for slug, (name, merges, _) in self.REPOS.items():
            for p in self.load(slug + ".peak.json")["processes"]:
                tool, suffix = self.TOOLS[p["tool"]]
                meta = self.load(slug + suffix + ".meta.json")
                want.append(f"| {merges} {name} | {tool} | {round(p['peak_rss_kb'] / MB):,} | "
                            f"{round(p['peak_tree_rss_kb'] / MB):,} | {round(meta['seconds']):,} | {meta['status']} |")
        self.assertEqual(re.findall(r"(?m)^\| \d+ (?:landed merges|pairs) \|.*$", doc), want)

    def test_no_local_path_is_committed(self):
        for f in glob.glob(os.path.join(RUN, "*")):
            with open(f, encoding="utf-8") as fh:
                self.assertNotRegex(fh.read(), r"/(tmp|home|root|Users)/", f)


if __name__ == "__main__":
    unittest.main()
