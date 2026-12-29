"""Offline self-test of the YonkBench harness (bead yonk-dff.8).

Runs the shipped task pairs with scripted fake agents, and the real-agent code
path with a stand-in CLI agent, so no model API key or network is needed.

    python3 -m unittest discover -s bench/yonkbench -q

The yonk-mode tests need a built yonk binary (`cargo build -p yonk`, or
YONK_BIN=/path/to/yonk); without one they are skipped with that reason, unless
YONKBENCH_REQUIRE_YONK=1 (set by the cargo test that runs this suite in CI).
"""
import concurrent.futures as cf
import io
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
import unittest.mock
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import yonkbench as sb  # noqa: E402

YONK = sb.find_yonk(os.environ.get("YONK_BIN"))
if os.environ.get("YONKBENCH_REQUIRE_YONK") == "1" and not YONK:
    raise SystemExit("YONKBENCH_REQUIRE_YONK=1 but no yonk binary: set YONK_BIN")
PAIRS = {p.id: p for p in sb.load_pairs(sb.DEFAULT_TASKS)}
NO_KEYS = {k: v for k, v in os.environ.items() if k not in ("ANTHROPIC_API_KEY", "OPENAI_API_KEY")}
TASKSET = {p.id: p for p in sb.load_pairs(sb.TASKSET)}

# A stand-in for a headless CLI agent (`claude -p <prompt> --output-format json`):
# makes the edit the prompt asks for, resolves conflict markers by keeping both
# sides, and prints a usage object like Claude Code does.
CLI_AGENT = textwrap.dedent('''
    import json, pathlib, re, sys
    prompt = sys.argv[1]
    if "conflict" in prompt:
        for f in pathlib.Path(".").glob("*.py"):
            s = f.read_text()
            if "<<<<<<<" in s:
                s = re.sub(r"^(<<<<<<<|=======|>>>>>>>|\\|\\|\\|\\|\\|\\|\\|).*\\n", "", s, flags=re.M)
                f.write_text(s)
    else:
        for name, op in (("mul", "*"), ("div", "/")):
            if f"{name}(a, b)" in prompt:
                with open("mathx.py", "a") as fh:
                    fh.write(f"\\n\\ndef {name}(a, b):\\n    return a {op} b\\n")
    print(json.dumps({"type": "result", "usage": {"input_tokens": 10, "output_tokens": 5}}))
''')


def cfg(workdir, agent="fake", agent_cmd=None, harness=None, max_retries=2):
    return sb.Config(agent, agent_cmd, harness, YONK, Path(workdir), max_retries, 600.0, False)


class Base(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="yonkbench-test-")

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)


class Pairs(Base):
    def test_shipped_pairs_load_and_have_mock_agents_and_expectations(self):
        # The published mock run needs at least 20 pairs, every agent scripted,
        # and an expected outcome per mode so a regression in either is caught.
        self.assertGreaterEqual(len(PAIRS), 20)
        self.assertGreaterEqual(len({p.language for p in PAIRS.values()}), 4)
        for p in PAIRS.values():
            self.assertGreaterEqual(len(p.agents), 2, p.id)
            self.assertTrue(all(a.scripted for a in p.agents), p.id)
            self.assertEqual(set(p.expect or {}), set(sb.MODES), p.id)

    def write_pair(self, name, pair, base=True):
        d = Path(self.dir) / name
        (d / "agents").mkdir(parents=True)
        if base:
            (d / "base").mkdir()
            (d / "base" / "a.py").write_text("x = 1\n")
        (d / "agents" / "a.sh").write_text("true\n")
        (d / "pair.json").write_text(json.dumps(pair))
        return d

    def test_invalid_pairs_are_rejected_with_a_reason(self):
        good_agent = {"id": "a", "prompt": "p", "fake": "agents/a.sh"}
        cases = [
            ("wrong-id", {"id": "other", "agents": [good_agent, {**good_agent, "id": "b"}]}, True, "directory name"),
            ("one-agent", {"id": "one-agent", "agents": [good_agent]}, True, "at least 2"),
            ("dup", {"id": "dup", "agents": [good_agent, good_agent]}, True, "unique"),
            ("no-base", {"id": "no-base", "agents": [good_agent, {**good_agent, "id": "b"}]}, False, "base/"),
            ("bad-fake", {"id": "bad-fake", "agents": [good_agent, {**good_agent, "id": "b", "fake": "nope.sh"}]},
             True, "fake"),
            ("bad-check", {"id": "bad-check", "check": 3, "agents": [good_agent, {**good_agent, "id": "b"}]},
             True, "check"),
            ("fake-and-edits", {"id": "fake-and-edits", "agents": [
                good_agent, {**good_agent, "id": "b", "edits": [{"file": "a.py", "append": "y = 2\n"}]}]},
             True, "both"),
            ("empty-edits", {"id": "empty-edits", "agents": [
                good_agent, {"id": "b", "prompt": "p", "edits": []}]}, True, "non-empty"),
            ("escaping-edit", {"id": "escaping-edit", "agents": [
                good_agent, {"id": "b", "prompt": "p", "edits": [{"file": "../x.py", "write": ""}]}]},
             True, "inside the repository"),
            ("git-dir-edit", {"id": "git-dir-edit", "agents": [
                good_agent, {"id": "b", "prompt": "p", "edits": [{"file": ".git/config", "write": ""}]}]},
             True, "inside the repository"),
            ("dot-edit", {"id": "dot-edit", "agents": [
                good_agent, {"id": "b", "prompt": "p", "edits": [{"file": ".", "write": ""}]}]},
             True, "inside the repository"),
            ("two-ops", {"id": "two-ops", "agents": [
                good_agent, {"id": "b", "prompt": "p", "edits": [{"file": "a.py", "write": "", "append": ""}]}]},
             True, "exactly one"),
            ("replace-without-with", {"id": "replace-without-with", "agents": [
                good_agent, {"id": "b", "prompt": "p", "edits": [{"file": "a.py", "replace": "x"}]}]},
             True, "`with`"),
            ("bad-regex", {"id": "bad-regex", "agents": [
                good_agent, {"id": "b", "prompt": "p", "edits": [{"file": "a.py", "sub": "(", "with": ""}]}]},
             True, "regex"),
            ("bad-expect-mode", {"id": "bad-expect-mode", "expect": {"svn": {}},
                                 "agents": [good_agent, {**good_agent, "id": "b"}]}, True, "expect"),
            ("bad-expect-key", {"id": "bad-expect-key", "expect": {"git": {"speed": 1}},
                                "agents": [good_agent, {**good_agent, "id": "b"}]}, True, "expect.git"),
            ("bad-kind", {"id": "bad-kind", "kind": "toy", "agents": [good_agent, {**good_agent, "id": "b"}]},
             True, "`kind`"),
            ("bad-category", {"id": "bad-category", "category": "easy",
                              "agents": [good_agent, {**good_agent, "id": "b"}]}, True, "`category`"),
            ("unpinned-repo", {"id": "unpinned-repo", "repo": {"url": "https://example.com/r", "rev": "v1.0.0"},
                               "agents": [good_agent, {**good_agent, "id": "b"}]}, False, "40-character"),
        ]
        for name, pair, base, msg in cases:
            with self.subTest(name):
                d = self.write_pair(name, pair, base)
                with self.assertRaises(sb.BenchError) as e:
                    sb.load_pair(d)
                self.assertIn(msg, str(e.exception))

    def test_unparsable_pair_json_is_an_error_not_a_crash(self):
        d = Path(self.dir) / "broken"
        d.mkdir()
        (d / "pair.json").write_text("{")
        with self.assertRaises(sb.BenchError):
            sb.load_pair(d)


class CannedEdits(Base):
    def test_apply_edits_replays_every_op(self):
        wt = Path(self.dir)
        (wt / "a.py").write_text("x = 1\ny = 2\n")
        sb.apply_edits(wt, [
            {"file": "a.py", "replace": "x = 1", "with": "x = 10"},
            {"file": "a.py", "sub": r"^y = \d+$", "with": "y = 20"},
            {"file": "a.py", "append": "z = 3\n"},
            {"file": "pkg/new.py", "write": "n = 0\n"},
            {"file": "pkg/log.txt", "append": "line\n"},
        ])
        self.assertEqual((wt / "a.py").read_text(), "x = 10\ny = 20\nz = 3\n")
        self.assertEqual((wt / "pkg" / "new.py").read_text(), "n = 0\n")
        self.assertEqual((wt / "pkg" / "log.txt").read_text(), "line\n")

    def test_an_edit_that_no_longer_applies_is_an_error_not_a_no_op(self):
        wt = Path(self.dir)
        (wt / "a.py").write_text("x = 1\n")
        cases = [
            ({"file": "a.py", "replace": "nope", "with": ""}, "not found"),
            ({"file": "a.py", "sub": "^nope$", "with": ""}, "not found"),
            ({"file": "missing.py", "replace": "x", "with": "y"}, "missing.py"),
            ({"file": "a.py", "sub": "x", "with": "\\9"}, "a.py"),
        ]
        for edit, msg in cases:
            with self.subTest(edit):
                with self.assertRaises(sb.BenchError) as e:
                    sb.apply_edits(wt, [edit])
                self.assertIn(msg, str(e.exception))
        self.assertEqual((wt / "a.py").read_text(), "x = 1\n")

    def test_estimate_tokens_is_deterministic_and_never_zero(self):
        self.assertEqual(sb.estimate_tokens("", ""), {"input": 1, "output": 1})
        diff = "--- a/x\n+++ b/x\n+abcd\n-old\n"
        self.assertEqual(sb.estimate_tokens("12345678", diff), {"input": (8 + len(diff)) // 4 + 1, "output": 2})


class AgentChoice(unittest.TestCase):
    def test_auto_picks_an_agent_from_the_api_keys_else_mock(self):
        cases = [
            ("no keys", "auto", {}, "mock"),
            ("blank key", "auto", {"ANTHROPIC_API_KEY": "  "}, "mock"),
            ("anthropic", "auto", {"ANTHROPIC_API_KEY": "k"}, "claude"),
            ("openai", "auto", {"OPENAI_API_KEY": "k"}, "codex"),
            ("both", "auto", {"ANTHROPIC_API_KEY": "k", "OPENAI_API_KEY": "k"}, "claude"),
            ("explicit wins", "mock", {"ANTHROPIC_API_KEY": "k"}, "mock"),
            ("explicit real", "codex", {}, "codex"),
        ]
        for name, requested, env, want in cases:
            with self.subTest(name):
                self.assertEqual(sb.resolve_agent(requested, env)[0], want)
        self.assertIn("not a result", sb.resolve_agent("auto", {})[1])


class Tokens(unittest.TestCase):
    def test_extract_tokens(self):
        claude = json.dumps({"type": "result", "usage": {"input_tokens": 100, "cache_read_input_tokens": 50,
                                                          "output_tokens": 20},
                             "modelUsage": {"m": {"inputTokens": 100, "outputTokens": 20}}})
        codex = "\n".join([
            json.dumps({"type": "thread.started"}),
            json.dumps({"type": "turn.completed", "usage": {"input_tokens": 7, "cached_input_tokens": 3,
                                                            "output_tokens": 2}}),
            "not json",
            json.dumps({"type": "turn.completed", "usage": {"input_tokens": 3, "output_tokens": 1}}),
        ])
        cases = [
            ("claude json", claude, {"input": 150, "output": 20}),
            ("codex jsonl", codex, {"input": 10, "output": 3}),
            ("no usage", "done\n", None),
            ("empty", "", None),
        ]
        for name, out, want in cases:
            with self.subTest(name):
                self.assertEqual(sb.extract_tokens(out), want)


class FindYonk(unittest.TestCase):
    """Bead yonk-8j9l: a stale release binary must not shadow a newer debug one."""

    def test_prefers_the_newest_build(self):
        # (case, {profile: mtime} of the builds present, expected profile or None)
        cases = [
            ("debug newer than a stale release", {"release": 1000, "debug": 2000}, "debug"),
            ("release newer than debug", {"release": 2000, "debug": 1000}, "release"),
            ("tie goes to release", {"release": 1500, "debug": 1500}, "release"),
            ("only debug", {"debug": 1000}, "debug"),
            ("only release", {"release": 1000}, "release"),
            ("no build: PATH", {}, None),
        ]
        for name, builds, want in cases:
            with self.subTest(name), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                for profile, mtime in builds.items():
                    exe = root / "target" / profile / "yonk"
                    exe.parent.mkdir(parents=True)
                    exe.write_text("")
                    os.utime(exe, (mtime, mtime))
                # A directory named like the binary is not a build.
                if "release" not in builds:
                    (root / "target" / "release" / "yonk").mkdir(parents=True)
                with unittest.mock.patch.object(sb.shutil, "which", return_value="/on/path/yonk"):
                    got = sb.find_yonk(None, root, environ={})
                if want is None:
                    self.assertEqual(got, "/on/path/yonk")
                else:
                    self.assertEqual(got, str(root / "target" / want / "yonk"))

    def test_finds_builds_under_cargo_target_dir(self):
        """Bead yonk-e92d: with CARGO_TARGET_DIR set, cargo builds there, not in
        `<repo>/target`; the newest build of either directory wins."""
        # (case, {(dir, profile): mtime} of the builds present, expected (dir, profile) or None)
        cases = [
            ("only under CARGO_TARGET_DIR", {("custom", "debug"): 1000}, ("custom", "debug")),
            ("custom release", {("custom", "release"): 1000}, ("custom", "release")),
            (
                "custom newer than a stale repo build",
                {("repo", "release"): 1000, ("custom", "debug"): 2000},
                ("custom", "debug"),
            ),
            (
                "repo build newer than custom",
                {("repo", "debug"): 2000, ("custom", "debug"): 1000},
                ("repo", "debug"),
            ),
            (
                "tie goes to CARGO_TARGET_DIR",
                {("repo", "release"): 1500, ("custom", "debug"): 1500},
                ("custom", "debug"),
            ),
            ("no build anywhere: PATH", {}, None),
        ]
        for name, builds, want in cases:
            with self.subTest(name), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp) / "repo"
                dirs = {"repo": root / "target", "custom": Path(tmp) / "shared-target"}
                for (where, profile), mtime in builds.items():
                    exe = dirs[where] / profile / "yonk"
                    exe.parent.mkdir(parents=True)
                    exe.write_text("")
                    os.utime(exe, (mtime, mtime))
                env = {"CARGO_TARGET_DIR": str(dirs["custom"])}
                with unittest.mock.patch.object(sb.shutil, "which", return_value="/on/path/yonk"):
                    got = sb.find_yonk(None, root, environ=env)
                if want is None:
                    self.assertEqual(got, "/on/path/yonk")
                else:
                    self.assertEqual(got, str(dirs[want[0]] / want[1] / "yonk"))

    def test_target_dirs(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertEqual(sb.target_dirs(root, {}), [root / "target"])
            self.assertEqual(sb.target_dirs(root, {"CARGO_TARGET_DIR": ""}), [root / "target"])
            other = root / "elsewhere"
            self.assertEqual(
                sb.target_dirs(root, {"CARGO_TARGET_DIR": str(other)}), [other, root / "target"]
            )
            # CARGO_TARGET_DIR pointing at the default directory is listed once.
            self.assertEqual(
                sb.target_dirs(root, {"CARGO_TARGET_DIR": str(root / "target")}),
                [root / "target"],
            )
            # A relative CARGO_TARGET_DIR is taken from the current directory, as cargo does.
            cwd = os.getcwd()
            os.chdir(tmp)
            try:
                self.assertEqual(
                    sb.target_dirs(Path("/nowhere"), {"CARGO_TARGET_DIR": "tgt"}),
                    [Path(os.path.abspath("tgt")), Path("/nowhere/target")],
                )
            finally:
                os.chdir(cwd)

    def test_explicit_path_wins_and_must_exist(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "my-yonk"
            exe.write_text("")
            self.assertEqual(sb.find_yonk(str(exe), Path(tmp)), str(exe))
            self.assertIsNone(sb.find_yonk(str(Path(tmp) / "missing"), Path(tmp)))

    def test_yonk_bin_env_beats_discovery_and_explicit_path_beats_it(self):
        """Bead yonk-f6hd: `run` honours $YONK_BIN like the test suite does, so
        the binary `cargo test` built is the one every episode runs."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "repo"
            built = root / "target" / "debug" / "yonk"
            built.parent.mkdir(parents=True)
            built.write_text("")
            env_bin = Path(tmp) / "env-yonk"
            env_bin.write_text("")
            explicit = Path(tmp) / "arg-yonk"
            explicit.write_text("")
            missing = str(Path(tmp) / "missing")
            # (case, --yonk, environ, expected)
            cases = [
                ("YONK_BIN beats a build under target/", None, {"YONK_BIN": str(env_bin)}, str(env_bin)),
                ("YONK_BIN beats CARGO_TARGET_DIR", None,
                 {"YONK_BIN": str(env_bin), "CARGO_TARGET_DIR": str(root / "target")}, str(env_bin)),
                ("--yonk beats YONK_BIN", str(explicit), {"YONK_BIN": str(env_bin)}, str(explicit)),
                ("missing YONK_BIN is an error, not a fallback", None, {"YONK_BIN": missing}, None),
                ("empty YONK_BIN means unset", None, {"YONK_BIN": ""}, str(built)),
            ]
            for name, arg, env, want in cases:
                with self.subTest(name):
                    self.assertEqual(sb.find_yonk(arg, root, environ=env), want)

    def test_run_honours_yonk_bin(self):
        with tempfile.TemporaryDirectory() as tmp:
            # run_main runs with NO_KEYS as the whole environment.
            with unittest.mock.patch.dict(NO_KEYS, {"YONK_BIN": str(Path(tmp) / "missing")}):
                rc, _, err = run_main("run", "--dry-run", "--modes", "yonk", "--out", str(Path(tmp) / "r.jsonl"))
            self.assertEqual(rc, 2, err)
            self.assertIn("yonk binary not found", err)
            self.assertIn("YONK_BIN", err)

    def test_relative_explicit_path_is_made_absolute(self):
        # Episodes run yonk from their own repositories; a relative --yonk must still resolve there.
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "my-yonk").write_text("")
            cwd = os.getcwd()
            os.chdir(tmp)
            try:
                got = sb.find_yonk("my-yonk", Path(tmp))
            finally:
                os.chdir(cwd)
            self.assertTrue(os.path.isabs(got), got)
            self.assertEqual(Path(got).name, "my-yonk")


class GitMode(Base):
    def test_adjacent_additions_conflict_then_retry_lands_both(self):
        ep = sb.run_episode(cfg(self.dir), PAIRS["py-adjacent-additions"], "git")
        self.assertEqual((ep["tasks_merged"], ep["conflicts"], ep["retries"]), (2, 1, 1))
        self.assertEqual(ep["broken_merges"], 0)
        self.assertTrue(ep["final_check_passed"])
        self.assertTrue(ep["dry_run"])
        self.assertTrue(ep["mock"])
        # The mock agent reports estimated tokens (three attempts: two tasks, one retry).
        self.assertGreater(ep["tokens"]["input"], 0)
        self.assertGreater(ep["tokens"]["output"], 0)
        self.assertEqual([t["conflicted_files"] for t in ep["tasks"] if t["conflicts"]], [["mathx.py"]])

    def test_three_agents_mock_run_is_deterministic(self):
        # yonk-dff.27: the three-agent episode used to land in real finish order, so its
        # git-mode conflict count flipped between 2 and 3 with thread scheduling.
        for i in range(3):
            ep = sb.run_episode(cfg(Path(self.dir) / str(i)), PAIRS["py-three-agents"], "git")
            with self.subTest(run=i):
                self.assertEqual((ep["tasks_merged"], ep["conflicts"], ep["retries"]), (3, 3, 3))
                self.assertEqual({t["id"]: t["conflicts"] for t in ep["tasks"]},
                                 {"sub": 0, "neg": 1, "half": 2})

    def test_mock_lands_in_fake_delay_order_not_real_finish_order(self):
        # `early` is due first on the virtual clock (fake_delay 0) but really finishes
        # last (its script sleeps); `late` is due at 0.5 and really finishes first.
        # The mock merge queue must land `early` first, so `late` takes the conflict.
        d = Path(self.dir) / "race"
        (d / "agents").mkdir(parents=True)
        (d / "base").mkdir()
        (d / "base" / "a.py").write_text("x = 1\n")
        (d / "agents" / "early.sh").write_text("sleep 1.5\necho 'early = 1' >> a.py\n")
        (d / "agents" / "late.sh").write_text("echo 'late = 1' >> a.py\n")
        (d / "pair.json").write_text(json.dumps({
            "id": "race", "kind": "cooperbench", "language": "python",
            "agents": [{"id": "early", "prompt": "p", "fake": "agents/early.sh", "fake_delay": 0},
                       {"id": "late", "prompt": "p", "fake": "agents/late.sh", "fake_delay": 0.5}]}))
        pair = sb.load_pair(d)
        ep = sb.run_episode(cfg(Path(self.dir) / "work"), pair, "git")
        self.assertEqual(ep["tasks_merged"], 2)
        self.assertEqual({t["id"]: t["conflicts"] for t in ep["tasks"]}, {"early": 0, "late": 1})

    def test_mock_does_not_sleep_for_fake_delay(self):
        # Ordering uses the virtual clock, so a mock agent must not really sleep for its
        # `fake_delay`: a pair with minutes of fake delay (canned edits and a `fake` script)
        # still finishes in seconds, and still lands in virtual-clock order.
        d = Path(self.dir) / "slow"
        (d / "agents").mkdir(parents=True)
        (d / "base").mkdir()
        (d / "base" / "a.py").write_text("x = 1\n")
        (d / "agents" / "late.sh").write_text("echo 'late = 1' >> a.py\n")
        (d / "pair.json").write_text(json.dumps({
            "id": "slow", "kind": "cooperbench", "language": "python",
            "agents": [{"id": "early", "prompt": "p", "fake_delay": 60,
                        "edits": [{"file": "a.py", "append": "early = 1\n"}]},
                       {"id": "late", "prompt": "p", "fake": "agents/late.sh", "fake_delay": 120}]}))
        pair = sb.load_pair(d)
        ep = sb.run_episode(cfg(Path(self.dir) / "work"), pair, "git")
        # A real sleep for any fake_delay would exceed 60s; setup time is not counted.
        self.assertLess(ep["wall_seconds"], 60)
        self.assertEqual(ep["tasks_merged"], 2)
        self.assertEqual({t["id"]: t["conflicts"] for t in ep["tasks"]}, {"early": 0, "late": 1})

    def test_clean_merge_that_breaks_the_tests_is_counted(self):
        ep = sb.run_episode(cfg(self.dir), PAIRS["py-rename-vs-new-caller"], "git")
        self.assertEqual((ep["tasks_merged"], ep["conflicts"]), (2, 0))
        self.assertEqual(ep["broken_merges"], 1)
        self.assertFalse(ep["final_check_passed"])

    def test_no_retries_leaves_the_task_unmerged(self):
        ep = sb.run_episode(cfg(self.dir, max_retries=0), PAIRS["py-same-line-conflict"], "git")
        self.assertEqual((ep["tasks_merged"], ep["conflicts"], ep["retries"]), (1, 1, 0))
        self.assertEqual(sorted(t["status"] for t in ep["tasks"]), ["conflict_unresolved", "merged"])

    def test_without_a_yonk_binary_yonk_check_is_not_run_and_reported_as_n_a(self):
        c = cfg(self.dir)
        c.yonk = None
        ep = sb.run_episode(c, PAIRS["py-rename-vs-new-caller"], "git")
        self.assertEqual([t["yonk_check"] for t in ep["tasks"]], [None, None])
        self.assertEqual((ep["yonk_check_runs"], ep["yonk_check_flagged"], ep["broken_merges_flagged"]), (0, 0, 0))
        self.assertIn("| n/a |", sb.render_report([ep]))

    def test_yonk_check_failure_is_recorded_as_an_error(self):
        bad = Path(self.dir) / "bad-yonk"
        bad.write_text("#!/bin/sh\necho boom >&2\nexit 1\n")
        bad.chmod(0o755)
        self.assertEqual(sb.run_yonk_check(str(bad), Path(self.dir), dict(os.environ), 30), {"error": "boom"})
        junk = Path(self.dir) / "junk-yonk"
        junk.write_text("#!/bin/sh\necho not json\nexit 2\n")
        junk.chmod(0o755)
        self.assertIn("error", sb.run_yonk_check(str(junk), Path(self.dir), dict(os.environ), 30))
        self.assertIn("error", sb.run_yonk_check(str(Path(self.dir) / "missing"), Path(self.dir),
                                                 dict(os.environ), 30))
        self.assertIsNone(sb.run_yonk_check(None, Path(self.dir), dict(os.environ), 30))

    def test_global_git_config_does_not_leak_into_the_baseline(self):
        env = sb.make_env(Path(self.dir), None)
        self.assertEqual(Path(env["GIT_CONFIG_GLOBAL"]).read_text(), "")
        self.assertEqual(env["GIT_CONFIG_NOSYSTEM"], "1")

    def test_real_agent_path_resolves_conflict_markers_and_counts_tokens(self):
        script = Path(self.dir) / "cli_agent.py"
        script.write_text(CLI_AGENT)
        c = cfg(Path(self.dir) / "work", agent="claude", agent_cmd=[sys.executable, str(script), "{prompt}"])
        ep = sb.run_episode(c, PAIRS["py-adjacent-additions"], "git")
        self.assertEqual((ep["tasks_merged"], ep["conflicts"], ep["retries"]), (2, 1, 1))
        self.assertTrue(ep["final_check_passed"])
        # Three agent runs (two tasks, one conflict resolution) at 10 + 5 tokens each.
        self.assertEqual(ep["tokens"], {"input": 30, "output": 15})
        self.assertFalse(ep["dry_run"])

    def test_agent_failure_is_recorded_not_merged(self):
        c = cfg(self.dir, agent="claude", agent_cmd=["false", "{prompt}"])
        ep = sb.run_episode(c, PAIRS["py-adjacent-additions"], "git")
        self.assertEqual(ep["tasks_merged"], 0)
        self.assertEqual({t["status"] for t in ep["tasks"]}, {"agent_error"})


class WorktreeSetup(Base):
    """A slow or failing `git worktree add` under load is retried, never scored around."""

    PAIR = "py-adjacent-additions"

    def patched_git(self, on_add):
        real = sb.git
        state = {"adds": 0}

        def fake(cwd, env, *args, **kw):
            if args[:2] == ("worktree", "add"):
                state["adds"] += 1
                on_add(state["adds"], args)
            return real(cwd, env, *args, **kw)

        return unittest.mock.patch.object(sb, "git", fake), state

    @staticmethod
    def fail(*_):
        raise sb.BenchError("simulated: index.lock exists")

    def assert_normal(self, ep):
        self.assertEqual((ep["tasks_merged"], ep["conflicts"], ep["retries"]), (2, 1, 1))
        self.assertEqual(ep["broken_merges"], 0)
        self.assertTrue(ep["final_check_passed"])

    def test_a_failed_worktree_add_is_retried(self):
        def first_fails(n, args):
            if n == 1:
                wt = Path(args[-2])
                wt.mkdir(parents=True, exist_ok=True)
                (wt / "stray").write_text("x")
                self.fail()
        p, st = self.patched_git(first_fails)
        with unittest.mock.patch.object(sb.time, "sleep"), p:
            ep = sb.run_episode(cfg(self.dir), PAIRS[self.PAIR], "git")
        self.assertGreater(st["adds"], 2)
        self.assert_normal(ep)

    def test_a_persistent_failure_is_raised_and_cleaned_up(self):
        p, _ = self.patched_git(lambda n, a: self.fail())
        with unittest.mock.patch.object(sb.time, "sleep"), p:
            with self.assertRaises(sb.BenchError) as e:
                sb.run_episode(cfg(self.dir), PAIRS[self.PAIR], "git")
        self.assertIn("could not create the worktree", str(e.exception))
        self.assertIn("not scored", str(e.exception))
        self.assertFalse((Path(self.dir) / self.PAIR / "git").exists())

    def test_a_persistent_failure_keeps_the_root_with_keep(self):
        c = cfg(self.dir)
        c.keep = True
        p, _ = self.patched_git(lambda n, a: self.fail())
        with unittest.mock.patch.object(sb.time, "sleep"), p:
            with self.assertRaises(sb.BenchError):
                sb.run_episode(c, PAIRS[self.PAIR], "git")
        self.assertTrue((Path(self.dir) / self.PAIR / "git" / "main").exists())

    def test_a_slow_worktree_add_changes_nothing(self):
        p, st = self.patched_git(lambda n, a: time.sleep(1.5))
        start = time.monotonic()
        with p:
            ep = sb.run_episode(cfg(self.dir), PAIRS[self.PAIR], "git")
        total = time.monotonic() - start
        self.assertEqual(st["adds"], 2)
        self.assert_normal(ep)
        self.assertLess(ep["wall_seconds"], total - 2.5)

    @unittest.skipUnless(YONK, "yonk binary not built (cargo build -p yonk, or set YONK_BIN)")
    def test_headsup_worktree_still_names_its_agent_after_a_retry(self):
        c = cfg(self.dir, agent="fake")
        c.keep = True
        p, _ = self.patched_git(lambda n, a: self.fail() if n == 1 else None)
        with unittest.mock.patch.object(sb.time, "sleep"), p:
            sb.run_episode(c, PAIRS[self.PAIR], "yonk", headsup="on")
        wts = sorted((Path(self.dir) / self.PAIR).glob("*/wt-*"))
        self.assertTrue(wts)
        for wt in wts:
            out = subprocess.run(["git", "-C", str(wt), "config", "--worktree", "yonk.agent"],
                                 capture_output=True, text=True).stdout.strip()
            self.assertEqual(out, wt.name[3:])


class MockHarnessErrors(Base):
    """Bead yonk-88th: in full verify runs on a loaded machine, GitMode and MockRun episodes came out
    with fewer tasks merged (go-rename-vs-new-caller "merged 1/2") because the shared disk filled up
    (ENOSPC). The mock attempt's failed write or commit was scored as an agent error, so the counts
    changed silently. A mock attempt that fails outside the task must fail the episode, loudly."""

    ENOSPC = OSError(28, "No space left on device")

    def pair_dir(self, agents, files=None):
        d = Path(self.dir) / "pair"
        (d / "agents").mkdir(parents=True)
        (d / "base").mkdir()
        (d / "base" / "a.py").write_text("x = 1\n")
        for name, body in (files or {}).items():
            (d / "agents" / name).write_text(body)
        (d / "pair.json").write_text(json.dumps({"id": "pair", "kind": "cooperbench", "language": "python",
                                                 "agents": agents}))
        return d

    def test_a_write_error_in_a_canned_edit_fails_the_episode_not_the_agent(self):
        real = sb.apply_edits
        calls = []

        def apply_then_disk_full(wt, edits):
            calls.append(wt)
            if "summary" in wt.name:
                raise self.ENOSPC
            real(wt, edits)

        for mode in sb.MODES if YONK else ("git",):
            with self.subTest(mode), unittest.mock.patch.object(sb, "apply_edits", apply_then_disk_full):
                with self.assertRaises(sb.BenchError) as e:
                    sb.run_episode(cfg(Path(self.dir) / mode), PAIRS["go-rename-vs-new-caller"], mode)
                msg = str(e.exception)
                self.assertIn("go-rename-vs-new-caller", msg)
                self.assertIn("summary", msg)
                self.assertIn("No space left on device", msg)
                # The failed episode's repositories are not left behind on the full disk.
                self.assertFalse((Path(self.dir) / mode / "go-rename-vs-new-caller" / mode).exists())
        self.assertTrue(calls)

    def test_a_failed_commit_of_a_mock_attempt_fails_the_episode(self):
        real = sb.commit_all

        def commit(cwd, env, msg):
            if "attempt" in msg:
                raise sb.BenchError(f"`git add -A` failed in {cwd}: fatal: unable to write loose object file: "
                                    "No space left on device")
            return real(cwd, env, msg)

        with unittest.mock.patch.object(sb, "commit_all", commit):
            with self.assertRaises(sb.BenchError) as e:
                sb.run_episode(cfg(self.dir), PAIRS["py-same-line-conflict"], "git")
        self.assertIn("unable to write loose object file", str(e.exception))

    def test_a_failing_fake_script_fails_the_mock_episode_with_its_stderr(self):
        d = self.pair_dir(
            [{"id": "ok", "prompt": "p", "edits": [{"file": "a.py", "append": "y = 1\n"}]},
             {"id": "full", "prompt": "p", "fake": "agents/full.sh", "fake_delay": 0.5}],
            {"full.sh": "echo 'a.py: No space left on device' >&2\nexit 1\n"})
        with self.assertRaises(sb.BenchError) as e:
            sb.run_episode(cfg(Path(self.dir) / "work"), sb.load_pair(d), "git")
        self.assertIn("agent exited 1: a.py: No space left on device", str(e.exception))

    def test_an_edit_that_no_longer_applies_is_still_an_agent_error(self):
        # Deterministic, and documented as an agent error: the task no longer applies.
        d = self.pair_dir([{"id": "ok", "prompt": "p", "edits": [{"file": "a.py", "append": "y = 1\n"}]},
                           {"id": "gone", "prompt": "p", "fake_delay": 0.5,
                            "edits": [{"file": "a.py", "replace": "nope", "with": "z"}]}])
        ep = sb.run_episode(cfg(Path(self.dir) / "work"), sb.load_pair(d), "git")
        self.assertEqual({t["id"]: t["status"] for t in ep["tasks"]}, {"ok": "merged", "gone": "agent_error"})

    def test_a_real_agent_that_cannot_start_is_still_recorded_not_raised(self):
        c = cfg(self.dir, agent="claude", agent_cmd=[str(Path(self.dir) / "no-such-agent"), "{prompt}"])
        ep = sb.run_episode(c, PAIRS["py-adjacent-additions"], "git")
        self.assertEqual({t["status"] for t in ep["tasks"]}, {"agent_error"})

    def test_the_episode_line_names_tasks_that_did_not_land_and_why(self):
        d = self.pair_dir([{"id": "ok", "prompt": "p", "edits": [{"file": "a.py", "append": "y = 1\n"}]},
                           {"id": "gone", "prompt": "p", "fake_delay": 0.5,
                            "edits": [{"file": "a.py", "replace": "nope", "with": "z"}]}])
        rc, _, err = run_main("run", "--dry-run", "--modes", "git", "--tasks", str(d.parent), "--pair", "pair",
                              "--out", str(Path(self.dir) / "r.jsonl"), "--workdir", str(Path(self.dir) / "w"))
        self.assertEqual(rc, 0, err)
        self.assertIn("pair [git]: merged 1/2", err)
        self.assertIn("; gone: agent_error (mock edit: a.py: text to replace not found)", err)

    def test_the_run_reports_a_harness_failure_instead_of_skewed_counts(self):
        real = sb.apply_edits

        def disk_full(wt, edits):
            if "summary" in wt.name:
                raise self.ENOSPC
            real(wt, edits)

        with unittest.mock.patch.object(sb, "apply_edits", disk_full):
            rc, _, err = run_main("run", "--dry-run", "--modes", "git", "--pair", "go-rename-vs-new-caller",
                                  "--check-expect", "--out", str(Path(self.dir) / "r.jsonl"),
                                  "--workdir", str(Path(self.dir) / "w"))
        self.assertEqual(rc, 1)
        self.assertIn("go-rename-vs-new-caller [git]: go-rename-vs-new-caller [git]: mock agent summary", err)
        self.assertIn("No space left on device", err)
        self.assertNotIn("merged 1/2", err)


class MergeErrors(Base):
    """A merge that fails with no unmerged files (bead yonk-ryn2) is its own outcome, not a conflict."""

    def run_with_refusing_hook(self, refusals):
        # A pre-merge-commit hook that refuses the first `refusals` merges into main, and git
        # merges that run it (the harness itself passes --no-verify, so drop that flag here).
        build, real_git = sb.build_repo, sb.git

        def build_with_hook(*a, **kw):
            main = build(*a, **kw)
            hook = main / ".git" / "hooks" / "pre-merge-commit"
            hook.write_text(textwrap.dedent(f"""\
                #!/bin/sh
                count="$(git rev-parse --absolute-git-dir)/refused"
                n=$(cat "$count" 2>/dev/null || echo 0)
                if [ "$n" -lt {refusals} ]; then
                    echo $((n + 1)) > "$count"
                    echo "hook says no" >&2
                    exit 1
                fi
                """))
            hook.chmod(0o755)
            return main

        def git_with_hooks(cwd, env, *args, check=True):
            if args[:2] == ("merge", "--no-ff"):
                args = tuple(a for a in args if a != "--no-verify")
            return real_git(cwd, env, *args, check=check)

        c = cfg(self.dir)
        c.keep = True
        c.yonk = None
        with unittest.mock.patch.object(sb, "build_repo", build_with_hook), \
                unittest.mock.patch.object(sb, "git", git_with_hooks):
            ep = sb.run_episode(c, PAIRS["py-adjacent-additions"], "git")
        return ep, Path(self.dir) / "py-adjacent-additions" / "git" / "main"

    def test_a_hook_refusing_the_merge_is_a_merge_error_not_a_conflict(self):
        ep, main = self.run_with_refusing_hook(1)
        self.assertEqual((ep["conflicts"], ep["retries"], ep["merge_errors"]), (0, 0, 1))
        self.assertEqual(ep["tasks_merged"], 1)
        failed = [t for t in ep["tasks"] if t["status"] == "merge_error"]
        self.assertEqual(len(failed), 1)
        self.assertEqual((failed[0]["merged"], failed[0]["conflicts"], failed[0]["attempts"]), (False, 0, 1))
        self.assertEqual(failed[0]["conflicted_files"], [])
        self.assertIn("hook says no", failed[0]["error"])
        # The refused merge was aborted: main is clean and the other task landed on it.
        self.assertFalse((main / ".git" / "MERGE_HEAD").exists())
        # (The pair's check leaves untracked caches; only tracked changes would be merge leftovers.)
        status = subprocess.run(["git", "status", "--porcelain", "--untracked-files=no"], cwd=main,
                                capture_output=True, text=True)
        self.assertEqual(status.stdout, "")
        self.assertEqual(sorted(t["status"] for t in ep["tasks"]), ["merge_error", "merged"])

    def test_merge_errors_show_in_the_report(self):
        ep, _ = self.run_with_refusing_hook(2)
        self.assertEqual((ep["tasks_merged"], ep["conflicts"], ep["merge_errors"]), (0, 0, 2))
        report = sb.render_report([ep])
        self.assertIn("| Merge errors |", report)
        self.assertIn("| git | 1 | 0 / 2 | 0 | 0 | 0 |", report)
        row = next(line for line in report.splitlines() if line.startswith("| git |"))
        self.assertTrue(row.endswith("| n/a | 2 |"), report)
        self.assertIn("| py-adjacent-additions | git | 0 / 2 | 0 | 0 | 0 | pass |", report)
        self.assertTrue(report.rstrip().endswith("| n/a | 2 |"), report)
        self.assertEqual(sb.summarize([ep])["git"]["merge_errors"], 2)

    def test_a_failed_merge_of_main_into_the_worktree_is_a_merge_error(self):
        # Real-agent path: after a conflict on main, main is merged into the agent's worktree.
        # When that fails with nothing to resolve, the agent is not asked to resolve markers.
        script = Path(self.dir) / "cli_agent.py"
        script.write_text(CLI_AGENT)
        c = cfg(Path(self.dir) / "work", agent="claude", agent_cmd=[sys.executable, str(script), "{prompt}"])
        c.yonk = None
        real_git = sb.git

        def git(cwd, env, *args, check=True):
            if args == ("merge", "--no-edit", "--no-verify", "main"):
                return subprocess.CompletedProcess(["git", *args], 128, "", "fatal: refusing to merge")
            return real_git(cwd, env, *args, check=check)

        with unittest.mock.patch.object(sb, "git", git):
            ep = sb.run_episode(c, PAIRS["py-adjacent-additions"], "git")
        self.assertEqual((ep["tasks_merged"], ep["conflicts"], ep["merge_errors"]), (1, 1, 1))
        failed = [t for t in ep["tasks"] if t["status"] == "merge_error"]
        self.assertEqual(len(failed), 1)
        self.assertEqual(failed[0]["error"], "fatal: refusing to merge")
        # Two agent runs, no resolve run.
        self.assertEqual([t["attempts"] for t in ep["tasks"]], [1, 1])
        self.assertEqual(ep["tokens"], {"input": 20, "output": 10})

    def test_git_error_prefers_stderr_and_is_shortened(self):
        cp = subprocess.CompletedProcess
        self.assertEqual(sb.git_error(cp([], 1, "out", " err \n")), "err")
        self.assertEqual(sb.git_error(cp([], 1, "out\n", "")), "out")
        self.assertEqual(sb.git_error(cp([], 3, "", "")), "exit 3")
        self.assertEqual(len(sb.git_error(cp([], 1, "", "x" * 2000))), 500)

    def test_report_reads_episodes_recorded_before_merge_errors(self):
        old = {"schema": 1, "pair": "p", "kind": "cooperbench", "language": "python", "mode": "git",
               "agent": "fake", "dry_run": True, "harness": None, "yonk_version": None, "wall_seconds": 1.0,
               "tasks_total": 2, "tasks_merged": 2, "conflicts": 0, "retries": 0, "broken_merges": 0,
               "final_check_passed": True, "tokens": None, "tasks": []}
        self.assertEqual(sb.summarize([old])["git"]["merge_errors"], 0)
        self.assertIn("| p | git | 2 / 2 | 0 | 0 | 0 | pass | 1.0 | n/a | 0 |", sb.render_report([old]))


class CheckOutcomeCapture(Base):
    """Bead yonk-hvg0: `run_check` keeps the verdict plus enough of the run to explain
    a failure without rerunning it -- exit status, timeout, bounded output tail. A
    check that ran is a verdict (exit 1: a failed test or a compile error); a check
    that timed out, was killed, or could not start is an infrastructure failure, and
    neither is ever a pass."""

    def make_pair(self, check):
        d = Path(self.dir) / "pair"
        (d / "base").mkdir(parents=True)
        (d / "base" / "a.txt").write_text("x\n")
        pair = {"id": "pair", "kind": "cooperbench", "language": "python",
                "agents": [{"id": "a", "prompt": "p"}, {"id": "b", "prompt": "p"}]}
        if check is not None:
            pair["check"] = check
        (d / "pair.json").write_text(json.dumps(pair))
        return sb.load_pair(d)

    def do_check(self, check, timeout=30.0):
        return sb.run_check(self.make_pair(check), Path(self.dir), dict(os.environ), timeout)

    def test_a_passing_check_passes_and_keeps_no_detail(self):
        out = self.do_check("echo all good")
        self.assertTrue(out.passed)
        self.assertTrue(out)  # truthy exactly when the check passed, like the Optional[bool] before
        self.assertEqual(out.exit_code, 0)
        self.assertEqual(out.detail, "")
        self.assertFalse(out.infrastructure_failure)

    def test_a_failing_check_keeps_its_exit_status_and_output_tail(self):
        out = self.do_check("echo 'stdout tail'; echo 'boom: 42 failed' >&2; exit 1")
        self.assertFalse(out.passed)
        self.assertFalse(out)
        self.assertEqual(out.exit_code, 1)
        self.assertIn("exited 1", out.detail)
        self.assertIn("stdout tail", out.detail)
        self.assertIn("boom: 42 failed", out.detail)
        self.assertFalse(out.infrastructure_failure, "a check that ran is a verdict, not infrastructure")

    def test_a_failing_check_with_no_output_still_says_why(self):
        out = self.do_check("exit 3")
        self.assertFalse(out.passed)
        self.assertEqual(out.exit_code, 3)
        self.assertIn("exited 3", out.detail)

    def test_a_timeout_is_never_a_pass_and_says_why(self):
        out = self.do_check("sleep 30", timeout=1.0)
        self.assertFalse(out.passed)
        self.assertTrue(out.timed_out)
        self.assertTrue(out.infrastructure_failure)
        self.assertIsNone(out.exit_code)
        self.assertIn("timed out after 1s", out.detail)

    def test_a_missing_tool_is_an_infrastructure_failure(self):
        out = self.do_check("definitely-not-a-command-yonk-hvg0")
        self.assertFalse(out.passed)
        self.assertIn(out.exit_code, (126, 127))
        self.assertTrue(out.infrastructure_failure)

    def test_an_os_error_starting_the_check_is_an_infrastructure_failure(self):
        missing = Path(self.dir) / "does-not-exist"
        out = sb.run_check(self.make_pair("exit 0"), missing, dict(os.environ), 30.0)
        self.assertFalse(out.passed)
        self.assertTrue(out.infrastructure_failure)
        self.assertIsNone(out.exit_code)
        self.assertIn("could not start", out.detail)

    def test_invalid_utf8_output_is_decoded_lossily_not_a_crash(self):
        # Emit raw invalid UTF-8 via Python rather than `printf '\xff'`, because POSIX/dash
        # printf only interprets octal escapes and prints `\xff` literally.
        script = "import sys; sys.stdout.buffer.write(b'bad \\xff\\xfe bytes\\n'); sys.exit(1)"
        out = self.do_check(f"{shlex.quote(sys.executable)} -c {shlex.quote(script)}")
        self.assertFalse(out.passed)
        self.assertIn("\ufffd", out.detail)

    def test_the_output_tail_is_bounded_and_keeps_the_last_lines(self):
        out = self.do_check("for i in $(seq 1 3000); do echo line-$i; done; exit 1")
        self.assertFalse(out.passed)
        self.assertLessEqual(len(out.detail), sb.CHECK_DETAIL_CHARS + 128)
        self.assertIn("line-3000", out.detail)

    def test_a_pair_without_a_check_is_none_and_never_infrastructure(self):
        out = self.do_check(None)
        self.assertIsNone(out.passed)
        self.assertFalse(out.infrastructure_failure)
        self.assertFalse(out)


class CheckInfrastructureFailure(Base):
    """Bead yonk-hvg0: a check that never ran to a verdict (timed out, killed, could not
    start) is infrastructure, not a task outcome. In a scripted run it must fail the
    episode loudly with the check's own output -- never be scored as a silent broken
    merge. A check that ran and exited 1 (a failed test or compile error) is a verdict
    about the merged code and is still scored, not raised."""

    def make_pair(self, check, edits_a, edits_b):
        d = Path(self.dir) / "pair"
        (d / "agents").mkdir(parents=True)
        (d / "base").mkdir()
        (d / "base" / "a.py").write_text("x = 1\n")
        (d / "pair.json").write_text(json.dumps({
            "id": "pair", "kind": "cooperbench", "language": "python", "check": check,
            "agents": [{"id": "a", "prompt": "p", "edits": edits_a},
                       {"id": "b", "prompt": "p", "edits": edits_b, "fake_delay": 0.5}]}))
        return sb.load_pair(d)

    INDEPENDENT = ([{"file": "a.py", "append": "y = 2\n"}], [{"file": "b.py", "write": "z = 3\n"}])

    def timed_out_episode(self, agent="fake", agent_timeout=1.0, keep=False, check="sleep 5"):
        pair = self.make_pair(check, *self.INDEPENDENT)
        c = sb.Config(agent, None, None, None, Path(self.dir) / "work", 2, agent_timeout, keep)
        return pair, c

    def test_a_timed_out_check_fails_a_scripted_episode_with_its_output(self):
        pair, c = self.timed_out_episode()
        with self.assertRaises(sb.BenchError) as e:
            sb.run_episode(c, pair, "git")
        msg = str(e.exception)
        # The episode is not scored, and the message says the check never ran to a verdict.
        self.assertIn("pair [git]", msg)
        self.assertIn("never ran to a verdict", msg)
        self.assertIn("timed out after 1s", msg)

    def test_a_timed_out_check_keeps_the_episode_when_asked(self):
        pair, c = self.timed_out_episode(keep=True)
        with self.assertRaises(sb.BenchError):
            sb.run_episode(c, pair, "git")
        # cfg.keep: the repositories are kept for inspection instead of removed.
        self.assertTrue((Path(self.dir) / "work" / "pair" / "git" / "main").is_dir())

    def test_a_final_check_timeout_fails_a_scripted_episode_too(self):
        # A check that passes on every merge but times out on the final check still fails
        # the episode: it is the same infrastructure failure, one stage later.
        pair, c = self.timed_out_episode(check="exit 0", agent_timeout=30.0)
        calls = {"n": 0}
        real = sb.run_check

        def time_out_only_on_final(p, main, env, timeout):
            out = real(p, main, env, timeout)
            calls["n"] += 1
            if calls["n"] > 2:  # the two merge checks pass; the final one times out
                return sb.CheckOutcome(passed=False, timed_out=True, exit_code=None,
                                       detail="`sleep` timed out after 1s")
            return out

        with unittest.mock.patch.object(sb, "run_check", time_out_only_on_final):
            with self.assertRaises(sb.BenchError) as e:
                sb.run_episode(c, pair, "git")
        self.assertIn("the final check never ran to a verdict", str(e.exception))

    def test_a_failed_but_completed_check_is_scored_not_raised(self):
        # A check that runs and exits 1 is a verdict about the merged code: it is scored
        # as a broken merge and a failed final check, never raised as infrastructure.
        pair = self.make_pair("exit 1", *self.INDEPENDENT)
        c = sb.Config("fake", None, None, None, Path(self.dir) / "work", 2, 30.0, False)
        ep = sb.run_episode(c, pair, "git")
        self.assertEqual(ep["broken_merges"], 2)
        self.assertFalse(ep["final_check_passed"])

    def test_a_real_agent_is_not_raised_on_an_infrastructure_failure(self):
        # The abort is for scripted runs, which must be deterministic. A real agent's run
        # is not deterministic, so an infrastructure failure there is recorded, not raised.
        pair, c = self.timed_out_episode(agent="claude", agent_timeout=1.0)
        script = Path(self.dir) / "cli.py"
        script.write_text(CLI_AGENT)
        c.agent_cmd = [sys.executable, str(script), "{prompt}"]
        ep = sb.run_episode(c, pair, "git")
        # Neither task merges (the real agent's edits do not match this pair's files), and
        # the timed-out check is recorded as a failure, not raised.
        self.assertEqual(ep["tasks_merged"], 0)
        self.assertFalse(ep["final_check_passed"])

    def test_the_diag_sink_records_every_check_with_its_context(self):
        pair = self.make_pair("exit 0", *self.INDEPENDENT)
        c = sb.Config("fake", None, None, None, Path(self.dir) / "work", 2, 30.0, False)
        diag: dict = {}
        ep = sb.run_episode(c, pair, "git", diag=diag)
        checks = diag["checks"]
        # Two clean merges, then the final check: three records, all passing.
        self.assertEqual([ch["stage"] for ch in checks], ["merge", "merge", "final"])
        self.assertEqual([ch["passed"] for ch in checks], [True, True, True])
        for ch in checks:
            self.assertEqual(ch["pair"], "pair")
            self.assertEqual(ch["mode"], "git")
            self.assertIn("exit_code", ch)
            self.assertIn("timed_out", ch)
        # The merge checks name the agent they checked; the final check does not.
        self.assertEqual([ch["agent"] for ch in checks], ["a", "b", None])
        # The published episode schema is unchanged: no check diagnostics leaked into it.
        self.assertNotIn("checks", ep)
        self.assertTrue(ep["final_check_passed"])


@unittest.skipUnless(YONK, "yonk binary not built (cargo build -p yonk, or set YONK_BIN)")
class YonkMode(Base):
    def test_yonk_removes_the_false_conflicts_git_hits(self):
        for pid in ("py-adjacent-additions", "ts-adjacent-additions"):
            with self.subTest(pid):
                ep = sb.run_episode(cfg(self.dir), PAIRS[pid], "yonk")
                self.assertEqual((ep["tasks_merged"], ep["conflicts"], ep["retries"]), (2, 0, 0))
                self.assertEqual(ep["broken_merges"], 0)
                self.assertIn(ep["final_check_passed"], (True, None))
                self.assertTrue(ep["yonk_version"])

    def test_yonk_still_conflicts_on_a_true_conflict(self):
        # A clean merge here would be a false clean merge: both agents changed the same line.
        ep = sb.run_episode(cfg(self.dir), PAIRS["py-same-line-conflict"], "yonk")
        self.assertEqual(ep["conflicts"], 1)
        self.assertEqual(ep["tasks"][1]["conflicted_files"], ["config.py"])

    def test_yonk_check_flags_the_cross_file_break_in_both_modes(self):
        for mode in sb.MODES:
            with self.subTest(mode):
                ep = sb.run_episode(cfg(self.dir), PAIRS["py-rename-vs-new-caller"], mode)
                self.assertEqual((ep["tasks_merged"], ep["broken_merges"]), (2, 1))
                self.assertEqual(ep["yonk_check_runs"], 2)
                self.assertEqual(ep["yonk_check_errors"], 0)
                # The first merge (the rename alone) is clear; the second lands the break.
                self.assertEqual((ep["yonk_check_flagged"], ep["broken_merges_flagged"]), (1, 1))
                flagged = [t for t in ep["tasks"] if t["yonk_check"]["clear"] is False]
                self.assertEqual(len(flagged), 1)
                self.assertFalse(flagged[0]["check_passed"])
                kinds = {f["kind"] for f in flagged[0]["yonk_check"]["findings"]}
                self.assertIn("broken-reference", kinds)
                self.assertIn("| 1 / 2 (1 broken) |", sb.render_report([ep]))

    def test_merge_check_gate_does_not_turn_a_flagged_merge_into_a_conflict(self):
        # `yonk init` installs a pre-merge-commit hook that stops a merge `yonk check` flags.
        # The harness must still land it (and score the break), not abort it as a conflict and
        # rerun the agent on the new main, which would hide the break from yonk check.
        c = cfg(self.dir)
        c.keep = True
        ep = sb.run_episode(c, PAIRS["py-rename-vs-new-caller"], "yonk")
        hook = Path(self.dir) / "py-rename-vs-new-caller" / "yonk" / "main" / ".git" / "hooks" / "pre-merge-commit"
        self.assertIn("yonk check", hook.read_text())
        self.assertEqual((ep["conflicts"], ep["retries"]), (0, 0))
        self.assertEqual([t["attempts"] for t in ep["tasks"]], [1, 1])

    def test_score_gate_counts_the_merge_the_gate_blocks_as_a_separate_metric(self):
        # Bead yonk-e99z: with --score-gate, yonk mode tries each clean merge with the
        # pre-merge-commit gate on. The break (second merge) is blocked; the rename alone is not.
        plain = sb.run_episode(cfg(self.dir), PAIRS["py-rename-vs-new-caller"], "yonk")
        c = cfg(self.dir)
        c.score_gate = True
        ep = sb.run_episode(c, PAIRS["py-rename-vs-new-caller"], "yonk")
        self.assertTrue(ep["gate_scored"])
        self.assertEqual((ep["merges_gated"], ep["merges_blocked"], ep["broken_merges_blocked"]), (2, 1, 1))
        blocked = [t for t in ep["tasks"] if t["gate_blocked"]]
        self.assertEqual(len(blocked), 1)
        self.assertFalse(blocked[0]["check_passed"])
        # A separate metric: the blocked merge still lands, and nothing else changes.
        for k in ("tasks_merged", "conflicts", "retries", "merge_errors", "broken_merges",
                  "yonk_check_flagged", "broken_merges_flagged", "final_check_passed"):
            self.assertEqual(ep[k], plain[k], k)
        self.assertEqual([t["attempts"] for t in ep["tasks"]], [1, 1])
        self.assertFalse(plain["gate_scored"])
        self.assertEqual((plain["merges_gated"], plain["merges_blocked"]), (0, 0))
        self.assertTrue(all(t["gate_blocked"] is None for t in plain["tasks"]))
        report = sb.render_report([ep])
        self.assertIn("| Blocked by merge gate |", report)
        self.assertIn("| 1 / 2 (1 broken) |\n", report)
        self.assertEqual(sb.summarize([ep])["yonk"]["merges_blocked"], 1)

    def test_score_gate_does_not_block_independent_additions(self):
        c = cfg(self.dir)
        c.score_gate = True
        ep = sb.run_episode(c, PAIRS["py-adjacent-additions"], "yonk")
        self.assertEqual((ep["merges_gated"], ep["merges_blocked"]), (2, 0))
        self.assertTrue(all(t["gate_blocked"] is False for t in ep["tasks"]))

    def test_score_gate_is_not_scored_in_git_mode(self):
        c = cfg(self.dir)
        c.score_gate = True
        ep = sb.run_episode(c, PAIRS["py-rename-vs-new-caller"], "git")
        self.assertFalse(ep["gate_scored"])
        self.assertEqual((ep["merges_gated"], ep["merges_blocked"]), (0, 0))
        self.assertIn("| n/a |", sb.render_report([ep, sb.run_episode(c, PAIRS["py-rename-vs-new-caller"], "yonk")]))

    def test_score_gate_from_the_cli(self):
        res = str(Path(self.dir) / "r.jsonl")
        rc, _, err = run_main("run", "--dry-run", "--score-gate", "--pair", "py-rename-vs-new-caller",
                              "--yonk", YONK, "--out", res)
        self.assertEqual(rc, 0, err)
        eps = {e["mode"]: e for e in sb.load_results([Path(res)])}
        self.assertEqual(eps["yonk"]["merges_blocked"], 1)
        self.assertFalse(eps["git"]["gate_scored"])
        rc, out, _ = run_main("report", res)
        self.assertIn("Blocked by merge gate", out)
        rc, out, _ = run_main("report", "--json", res)
        self.assertEqual(json.loads(out)["yonk"]["broken_merges_blocked"], 1)

    def test_yonk_check_is_clear_on_independent_additions(self):
        ep = sb.run_episode(cfg(self.dir), PAIRS["py-adjacent-additions"], "yonk")
        self.assertEqual((ep["yonk_check_runs"], ep["yonk_check_flagged"]), (2, 0))
        self.assertTrue(all(t["yonk_check"] == {"clear": True, "findings": []} for t in ep["tasks"]))

    def test_yonk_init_files_are_committed_on_main(self):
        c = cfg(self.dir)
        c.keep = True
        sb.run_episode(c, PAIRS["ts-adjacent-additions"], "yonk")
        attrs = Path(self.dir) / "ts-adjacent-additions" / "yonk" / "main" / ".gitattributes"
        self.assertIn("merge=yonk", attrs.read_text())


def run_main(*argv):
    """Run the CLI in-process with no API keys in the environment."""
    out, err = io.StringIO(), io.StringIO()
    old = dict(os.environ)
    os.environ.clear()
    os.environ.update(NO_KEYS)
    try:
        with redirect_stdout(out), redirect_stderr(err):
            rc = sb.main(list(argv))
    finally:
        os.environ.clear()
        os.environ.update(old)
    return rc, out.getvalue(), err.getvalue()


class Cli(Base):
    def run_cli(self, *argv):
        return run_main(*argv)

    def test_dry_run_writes_episodes_and_report_marks_them(self):
        res = str(Path(self.dir) / "r.jsonl")
        rc, _, err = self.run_cli("run", "--dry-run", "--modes", "git", "--pair", "ts-adjacent-additions",
                                  "--pair", "py-adjacent-additions", "--out", res, "--jobs", "2")
        self.assertEqual(rc, 0, err)
        eps = sb.load_results([Path(res)])
        self.assertEqual(sorted(e["pair"] for e in eps), ["py-adjacent-additions", "ts-adjacent-additions"])
        rc, out, _ = self.run_cli("report", res)
        self.assertEqual(rc, 0)
        self.assertIn("MOCK RUN", out)
        self.assertIn("DRY RUN", out)
        self.assertIn("| git | 2 | 4 / 4 | 2 | 2 | 0 |", out)
        rc, out, _ = self.run_cli("report", "--json", res)
        self.assertEqual(json.loads(out)["git"]["tasks_merged"], 4)

    def test_relative_tasks_dir_runs_the_fake_agents(self):
        res = str(Path(self.dir) / "r.jsonl")
        cwd = os.getcwd()
        os.chdir(sb.HERE)
        try:
            rc, _, err = self.run_cli("run", "--dry-run", "--modes", "git", "--tasks", "taskset",
                                      "--kind", "cooperbench", "--pair", "py-independent-files", "--out", res)
        finally:
            os.chdir(cwd)
        self.assertEqual(rc, 0, err)
        self.assertEqual(sb.load_results([Path(res)])[0]["tasks_merged"], 2)

    def test_bad_arguments_exit_2_with_a_message(self):
        cases = [
            (["run", "--dry-run", "--agent", "claude"], "--dry-run"),
            (["run", "--agent", "claude", "--agent-cmd", "claude -p"], "{prompt}"),
            (["run", "--agent-cmd", "x {prompt}"], "real --agent"),
            (["run", "--dry-run", "--modes", "git,svn"], "--modes"),
            (["run", "--dry-run", "--modes", "git", "--pair", "nope"], "unknown pair"),
        ]
        for argv, msg in cases:
            with self.subTest(argv):
                rc, _, err = self.run_cli(*argv, "--out", str(Path(self.dir) / "x.jsonl"))
                self.assertEqual(rc, 2)
                self.assertIn(msg, err)

    def test_report_rejects_files_that_are_not_results(self):
        bad = Path(self.dir) / "bad.jsonl"
        bad.write_text('{"schema": 99}\n')
        rc, _, err = self.run_cli("report", str(bad))
        self.assertEqual(rc, 2)
        self.assertIn("not a YonkBench episode", err)

    def test_score_gate_needs_yonk_mode(self):
        rc, _, err = self.run_cli("run", "--dry-run", "--score-gate", "--modes", "git",
                                  "--pair", "py-adjacent-additions", "--out", str(Path(self.dir) / "r.jsonl"))
        self.assertEqual(rc, 2)
        self.assertIn("--score-gate", err)

    def test_report_has_no_gate_column_without_score_gate(self):
        res = str(Path(self.dir) / "r.jsonl")
        rc, _, err = self.run_cli("run", "--dry-run", "--modes", "git", "--pair", "py-adjacent-additions",
                                  "--out", res)
        self.assertEqual(rc, 0, err)
        rc, out, _ = self.run_cli("report", res)
        self.assertNotIn("Blocked by merge gate", out)

    def test_report_reads_episodes_recorded_before_yonk_check(self):
        old = {"schema": 1, "pair": "p", "kind": "cooperbench", "language": "python", "mode": "git",
               "agent": "fake", "dry_run": True, "harness": None, "yonk_version": None, "wall_seconds": 1.0,
               "tasks_total": 2, "tasks_merged": 2, "conflicts": 0, "retries": 0, "broken_merges": 1,
               "final_check_passed": False, "tokens": None, "tasks": []}
        res = Path(self.dir) / "old.jsonl"
        res.write_text(json.dumps(old) + "\n")
        rc, out, err = self.run_cli("report", str(res))
        self.assertEqual(rc, 0, err)
        self.assertIn("| p | git | 2 / 2 | 0 | 0 | 1 | FAIL | 1.0 | n/a |", out)

    def test_check_expect_catches_a_changed_outcome(self):
        pair = PAIRS["py-adjacent-additions"]
        ep = {"pair": pair.id, "mode": "git", **pair.expect["git"]}
        self.assertEqual(sb.expect_mismatches([pair], [ep]), [])
        self.assertEqual(sb.expect_mismatches([pair], [{**ep, "conflicts": 0}]),
                         [f"{pair.id} [git]: conflicts is 0, expected 1"])
        other = {**ep, "pair": "ts-adjacent-additions"}
        self.assertEqual(sb.expect_mismatches([pair], [other]), [f"{pair.id} [git]: no episode"])
        # A mode that was not run is not a mismatch.
        self.assertEqual(sb.expect_mismatches([pair], []), [])

    def test_check_expect_refuses_a_real_agent(self):
        rc, _, err = self.run_cli("run", "--agent", "claude", "--agent-cmd", "true {prompt}", "--modes", "git",
                                  "--pair", "py-adjacent-additions", "--check-expect",
                                  "--out", str(Path(self.dir) / "x.jsonl"))
        self.assertEqual(rc, 2)
        self.assertIn("mock run", err)

    def test_validate_lists_the_pairs(self):
        rc, out, _ = self.run_cli("validate")
        self.assertEqual(rc, 0)
        self.assertIn(f"{len(PAIRS)} pairs OK", out)


# --------------------------------------------------------------------------- the task set (bead yonk-egv)

GIT_ENV = {**os.environ, "GIT_CONFIG_NOSYSTEM": "1", "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@localhost",
           "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@localhost"}


def node_strips_types():
    """The TypeScript checks run .ts tests on Node's built-in type stripping (Node 22.6+)."""
    if not shutil.which("node"):
        return False
    p = subprocess.run(["node", "--experimental-strip-types", "-e", "0"], capture_output=True)
    return p.returncode == 0


TOOLS = {"python": bool(shutil.which("python3")), "typescript": node_strips_types(), "go": bool(shutil.which("go"))}
COOPER = [p for p in TASKSET.values() if p.kind == "cooperbench"]


class TaskSetBase(Base):
    def need_tool(self, pair):
        if not TOOLS.get(pair.language):
            self.skipTest(f"{pair.id}: no toolchain for {pair.language}")

    def checkout(self, pair, name):
        d = Path(self.dir) / pair.id / name
        shutil.copytree(pair.base, d)
        return d

    def check(self, pair, d):
        # A CheckOutcome: truthy exactly when the check passed, with the exit status
        # and output tail to explain a failure (bead yonk-hvg0).
        return sb.run_check(pair, d, sb.make_env(Path(self.dir), None), 300.0)

    def fake(self, pair, agent, d):
        p = subprocess.run(["bash", str(pair.dir / agent.fake)], cwd=d, capture_output=True, text=True, timeout=120)
        self.assertEqual(p.returncode, 0, f"{pair.id}/{agent.id}: {p.stderr}")


class TaskSet(TaskSetBase):
    def test_task_set_is_big_enough_and_mixed(self):
        self.assertGreaterEqual(len(TASKSET), 20)
        kinds = [p.kind for p in TASKSET.values()]
        self.assertGreaterEqual(kinds.count("cooperbench"), 15)
        self.assertGreaterEqual(kinds.count("repo"), 4)
        self.assertEqual({p.language for p in COOPER}, {"python", "typescript", "go"})
        self.assertEqual({p.category for p in COOPER}, set(sb.CATEGORIES))
        self.assertTrue(any(len(p.agents) > 2 for p in COOPER), "no pair with more than two agents")
        self.assertFalse(set(TASKSET) & set(PAIRS), "task set reuses a harness self-test pair id")

    def test_every_pair_is_complete(self):
        for p in TASKSET.values():
            with self.subTest(p.id):
                self.assertIn(p.category, sb.CATEGORIES)
                self.assertTrue(p.check, "every task-set pair needs a check, or broken merges go unseen")
                self.assertTrue(p.source)
                if p.kind == "cooperbench":
                    self.assertIsNotNone(p.base)
                    self.assertTrue(all(a.fake for a in p.agents), "cooperbench pairs ship fake agents")
                else:
                    self.assertTrue(p.repo["url"].startswith("https://"), p.repo["url"])
                    self.assertRegex(p.repo["rev"], r"^[0-9a-f]{40}$")
                    self.assertIsNone(p.base)

    def test_base_passes_and_each_agent_alone_passes_the_check(self):
        # A task that fails on its own, or a check that fails on the base, would make every merge look broken.
        for p in COOPER:
            with self.subTest(p.id):
                self.need_tool(p)
                self.assertTrue(self.check(p, self.checkout(p, "base")), "check fails on the base")
                for a in p.agents:
                    d = self.checkout(p, a.id)
                    self.fake(p, a, d)
                    self.assertTrue(self.check(p, d), f"check fails after {a.id} alone")

    def test_semantic_break_pairs_really_break(self):
        # Each agent is right alone; both together fail the check. That is what the pair measures.
        for p in (p for p in COOPER if p.category == "semantic-break"):
            with self.subTest(p.id):
                self.need_tool(p)
                d = self.checkout(p, "both")
                for a in p.agents:
                    self.fake(p, a, d)
                self.assertFalse(self.check(p, d))

    def test_git_dry_run_matches_each_pair_category(self):
        for p in COOPER:
            with self.subTest(p.id):
                self.need_tool(p)
                # `diag` keeps every check's run (verdict, exit status, output tail) so a
                # failure below can carry why a check failed, not just that it did (bead yonk-hvg0).
                diag: dict = {}
                ep = sb.run_episode(cfg(self.dir), p, "git", diag=diag)
                self.assertEqual(ep["tasks_merged"], ep["tasks_total"], ep["tasks"])
                if p.category == "independent":
                    self.assertEqual(ep["conflicts"], 0)
                elif p.category != "semantic-break":
                    # A pair built to measure conflicts that git merges cleanly measures nothing.
                    self.assertGreaterEqual(ep["conflicts"], 1)
                if p.category == "semantic-break":
                    self.assertEqual(ep["conflicts"], 0)
                    self.assertGreaterEqual(ep["broken_merges"], 1)
                    self.assertFalse(ep["final_check_passed"])
                else:
                    self.assertEqual(ep["broken_merges"], 0, f"tasks={ep['tasks']} checks={diag}")
                    self.assertTrue(ep["final_check_passed"], f"tasks={ep['tasks']} checks={diag}")


class GoPairLoad(TaskSetBase):
    """Bead yonk-hvg0: the two Go pairs whose every check must pass -- go-same-line-conflict
    and go-struct-fields -- run repeatedly and concurrently, the load a busy machine puts
    on `go test`. A check that hiccups there used to surface as a `broken_merges` flake
    with nothing to explain it; now the episode fails loudly, and the diagnostics say what
    the check did. The root cause of the flake itself stayed unconfirmed offline (a 12-core
    machine did not reproduce it); these tests keep it loud and diagnosable wherever it
    happens."""

    GO_PAIRS = ("go-same-line-conflict", "go-struct-fields")

    def episodes_under_load(self, pair, rounds=2, concurrent=3):
        """`rounds` batches of `concurrent` episodes of `pair`, each in its own workdir
        (one episode per (pair, variant) directory, so batches cannot collide). Returns
        (label, episode, check-diagnostics) triples."""
        out = []
        for r in range(rounds):
            def run(i):
                diag: dict = {}
                ep = sb.run_episode(cfg(Path(self.dir) / f"load-{r}-{i}"), pair, "git", diag=diag)
                return f"round {r} batch {i}", ep, diag
            with cf.ThreadPoolExecutor(max_workers=concurrent) as pool:
                out.extend(pool.map(run, range(concurrent)))
        return out

    def test_both_go_pairs_land_both_tasks_with_their_conflict_and_retry_under_load(self):
        for pid in self.GO_PAIRS:
            pair = TASKSET[pid]
            self.need_tool(pair)
            for label, ep, diag in self.episodes_under_load(pair):
                with self.subTest(f"{pid} {label}"):
                    self.assertEqual(ep["tasks_merged"], ep["tasks_total"])
                    self.assertEqual(ep["tasks_merged"], 2)
                    # Both agents edit the same spot: git conflicts once, the scripted
                    # agent redoes its edit on the new main, and both tasks land.
                    self.assertEqual((ep["conflicts"], ep["retries"]), (1, 1))
                    self.assertEqual(ep["broken_merges"], 0, f"tasks={ep['tasks']} checks={diag}")
                    self.assertTrue(ep["final_check_passed"], f"tasks={ep['tasks']} checks={diag}")
                    failed = [c for c in diag["checks"] if c["passed"] is not True]
                    self.assertEqual(failed, [], f"checks that did not pass: {failed}")
                    # Every recorded check names the episode and stage it ran in.
                    self.assertTrue(all(c["pair"] == pid and c["mode"] == "git" for c in diag["checks"]),
                                    diag["checks"])
                    self.assertEqual([c["stage"] for c in diag["checks"]], ["merge", "merge", "final"])

    def test_same_line_conflict_still_conflicts_though_either_value_passes(self):
        # The check only tests that the page size is positive, so either return value
        # passes it: a merge that silently dropped one agent's value would look fine.
        # The recorded conflict is what keeps that silent drop from passing unnoticed.
        pair = TASKSET["go-same-line-conflict"]
        self.need_tool(pair)
        c = cfg(Path(self.dir) / "work")
        c.keep = True
        ep = sb.run_episode(c, pair, "git")
        self.assertEqual((ep["tasks_merged"], ep["conflicts"], ep["retries"]), (2, 1, 1))
        ten = next(t for t in ep["tasks"] if t["id"] == "ten")
        self.assertEqual(ten["conflicted_files"], ["limits.go"])
        self.assertEqual((ep["broken_merges"], ep["final_check_passed"]), (0, True))
        main = Path(self.dir) / "work" / "go-same-line-conflict" / "git" / "main"
        src = (main / "limits.go").read_text()
        self.assertEqual(src.count("return "), 1, src)  # one value, not a mangled merge of both
        self.assertIn("return 10", src)  # the retried agent's value landed last
        self.assertTrue(self.check(pair, main))

    def test_struct_fields_keeps_both_fields_methods_and_tests(self):
        pair = TASKSET["go-struct-fields"]
        self.need_tool(pair)
        c = cfg(Path(self.dir) / "work")
        c.keep = True
        ep = sb.run_episode(c, pair, "git")
        self.assertEqual(ep["tasks_merged"], 2)
        self.assertEqual((ep["conflicts"], ep["retries"]), (1, 1))
        self.assertEqual((ep["broken_merges"], ep["final_check_passed"]), (0, True))
        main = Path(self.dir) / "work" / "go-struct-fields" / "git" / "main"
        src = (main / "server.go").read_text()
        self.assertIn("TLS  bool", src)  # the tls agent's field
        self.assertIn("TimeoutSec int", src)  # the timeout agent's field
        self.assertIn("func (c Config) Scheme() string", src)
        self.assertIn("func (c Config) HasTimeout() bool", src)
        self.assertTrue((main / "tls_test.go").is_file())
        self.assertTrue((main / "timeout_test.go").is_file())
        self.assertTrue(self.check(pair, main))

    def test_rename_vs_caller_still_counts_its_genuine_break(self):
        # The negative control: this pair's failing check is the merge's own doing (a
        # compile error), so it must still count as a broken merge -- and the kept
        # output must say why, with the failing task named.
        pair = TASKSET["go-rename-vs-caller"]
        self.need_tool(pair)
        diag: dict = {}
        ep = sb.run_episode(cfg(Path(self.dir) / "work"), pair, "git", diag=diag)
        self.assertEqual((ep["tasks_merged"], ep["broken_merges"], ep["final_check_passed"]), (2, 1, False))
        broken = next(t for t in ep["tasks"] if t["check_passed"] is False)
        self.assertEqual(broken["id"], "lookup")
        failed = [c for c in diag["checks"] if c["passed"] is False]
        self.assertEqual([(c["stage"], c["agent"]) for c in failed], [("merge", "lookup"), ("final", None)])
        self.assertTrue(any("Parse" in c["detail"] for c in failed), f"the compile error is missing: {failed}")


@unittest.skipUnless(YONK, "yonk binary not built (cargo build -p yonk, or set YONK_BIN)")
class TaskSetYonk(TaskSetBase):
    def test_yonk_dry_run_never_merges_falsely(self):
        for p in COOPER:
            with self.subTest(p.id):
                self.need_tool(p)
                ep = sb.run_episode(cfg(self.dir), p, "yonk")
                self.assertEqual(ep["tasks_merged"], ep["tasks_total"], ep["tasks"])
                if p.category == "true-conflict":
                    # Both agents set one value differently: a clean merge would silently drop one of them.
                    self.assertGreaterEqual(ep["conflicts"], 1)
                if p.category == "semantic-break":
                    self.assertFalse(ep["final_check_passed"])
                else:
                    self.assertEqual(ep["broken_merges"], 0, "yonk merged cleanly into failing code")
                    self.assertTrue(ep["final_check_passed"])


class RepoTasks(Base):
    """Repo tasks are built from a pinned commit. Offline here: a local repository stands in for the URL."""

    def make_upstream(self):
        up = Path(self.dir) / "upstream"
        up.mkdir()
        run = lambda *a: subprocess.run(["git", *a], cwd=up, env=GIT_ENV, check=True, capture_output=True, text=True)
        run("init", "-q", "-b", "trunk")
        (up / "lib.py").write_text("def one():\n    return 1\n")
        run("add", "-A")
        run("commit", "-q", "-m", "pinned")
        pinned = run("rev-parse", "HEAD").stdout.strip()
        (up / "lib.py").write_text("def one():\n    return 'moved on'\n")
        run("commit", "-q", "-am", "later")
        return up, pinned

    def write_repo_pair(self, up, rev, fakes=True):
        d = Path(self.dir) / "tasks" / "local-repo"
        (d / "agents").mkdir(parents=True)
        agents = []
        for name in ("two", "three"):
            n = {"two": 2, "three": 3}[name]
            (d / "agents" / f"{name}.sh").write_text(f"printf '\\n\\ndef {name}():\\n    return {n}\\n' >> lib.py\n")
            agents.append({"id": name, "prompt": f"add {name}()", **({"fake": f"agents/{name}.sh"} if fakes else {})})
        pair = {"id": "local-repo", "kind": "repo", "language": "python", "category": "false-conflict",
                "check": "python3 -c 'import lib; assert lib.one() == 1'",
                "repo": {"url": up.resolve().as_uri(), "rev": rev}, "agents": agents}
        (d / "pair.json").write_text(json.dumps(pair))
        return d

    def test_repo_task_starts_from_the_pinned_commit_not_the_tip(self):
        up, pinned = self.make_upstream()
        p = sb.load_pair(self.write_repo_pair(up, pinned))
        c = cfg(Path(self.dir) / "work")
        c.keep = True
        ep = sb.run_episode(c, p, "git")
        self.assertEqual(ep["tasks_merged"], 2)
        self.assertTrue(ep["final_check_passed"], "the check sees the later commit, not the pinned one")
        main = Path(self.dir) / "work" / "local-repo" / "git" / "main"
        log = subprocess.run(["git", "log", "--format=%s", "--first-parent", "main"], cwd=main, env=GIT_ENV,
                             capture_output=True, text=True, check=True).stdout.split("\n")
        self.assertIn("pinned", log)
        self.assertNotIn("later", log)

    def test_dry_run_of_repo_tasks_without_fakes_points_to_kind(self):
        up, pinned = self.make_upstream()
        self.write_repo_pair(up, pinned, fakes=False)
        tasks = str(Path(self.dir) / "tasks")
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            rc = sb.main(["run", "--dry-run", "--modes", "git", "--tasks", tasks, "--out", str(Path(self.dir) / "r")])
        self.assertEqual(rc, 2)
        self.assertIn("--kind cooperbench", err.getvalue())
        with redirect_stdout(out), redirect_stderr(err):
            rc = sb.main(["run", "--dry-run", "--modes", "git", "--tasks", tasks, "--kind", "cooperbench",
                          "--out", str(Path(self.dir) / "r")])
        self.assertEqual(rc, 2)
        self.assertIn("no task pairs", err.getvalue())

    def tip(self, up):
        return subprocess.run(["git", "rev-parse", "HEAD"], cwd=up, env=GIT_ENV, check=True, capture_output=True,
                              text=True).stdout.strip()

    def test_baseline_runs_the_check_on_the_pinned_commit(self):
        """Bead yonk-l166: the check runs on the pinned commit, not the tip, before any agent."""
        up, pinned = self.make_upstream()
        c = cfg(Path(self.dir) / "work")
        b = sb.run_baseline(c, sb.load_pair(self.write_repo_pair(up, pinned)))
        self.assertTrue(b.passed, b.detail)
        self.assertEqual(b.pair, "local-repo")
        # The tip breaks the check: pinned there, the baseline fails and says why.
        b = sb.run_baseline(c, sb.load_pair(self.write_repo_pair_at(up, self.tip(up))))
        self.assertFalse(b.passed)
        self.assertIn("exited 1", b.detail)
        self.assertIn("AssertionError", b.detail)
        # An unreachable commit is a failed baseline, not a crash.
        b = sb.run_baseline(c, sb.load_pair(self.write_repo_pair_at(up, "0" * 40)))
        self.assertFalse(b.passed)
        self.assertIn("could not build the pinned commit", b.detail)
        self.assertFalse((Path(self.dir) / "work" / "local-repo" / "baseline").exists(), "cleaned up")

    def write_repo_pair_at(self, up, rev):
        d = Path(self.dir) / "tasks" / "local-repo"
        if d.exists():
            shutil.rmtree(d)
        return self.write_repo_pair(up, rev)

    def test_run_skips_a_pair_whose_check_fails_on_its_pinned_commit(self):
        up, _ = self.make_upstream()
        self.write_repo_pair(up, self.tip(up))
        tasks, res = str(Path(self.dir) / "tasks"), Path(self.dir) / "r.jsonl"
        rc, _, err = run_main("run", "--dry-run", "--modes", "git", "--tasks", tasks, "--out", str(res))
        self.assertEqual(rc, 1, err)
        self.assertIn("baseline local-repo: check FAILS on pinned commit", err)
        self.assertIn("local-repo: skipped, its check fails on the pinned commit", err)
        self.assertIn("0/1 episodes written", err)
        self.assertEqual(res.read_text() if res.exists() else "", "", "no episode for a broken task")
        # --no-baseline runs it anyway; the broken check then shows as a failed final check.
        rc, _, err = run_main("run", "--dry-run", "--modes", "git", "--tasks", tasks, "--out", str(res),
                              "--no-baseline")
        self.assertEqual(rc, 0, err)
        self.assertNotIn("baseline", err)
        ep = sb.load_results([res])[0]
        self.assertFalse(ep["final_check_passed"])
        self.assertNotIn("baseline_check_passed", ep)

    def test_run_checks_the_pinned_commit_once_then_runs_every_mode(self):
        up, pinned = self.make_upstream()
        self.write_repo_pair(up, pinned)
        modes = "git,yonk" if YONK else "git"
        res = Path(self.dir) / "r.jsonl"
        args = ["run", "--dry-run", "--modes", modes, "--tasks", str(Path(self.dir) / "tasks"), "--out", str(res)]
        if YONK:
            args += ["--yonk", YONK]
        calls = []
        real = sb.run_baseline
        with unittest.mock.patch.object(sb, "run_baseline", lambda c, p: calls.append(p.id) or real(c, p)):
            rc, _, err = run_main(*args)
        self.assertEqual(rc, 0, err)
        self.assertEqual(calls, ["local-repo"], "once per pair, not once per mode")
        self.assertIn("baseline local-repo: check passes on pinned commit %s" % pinned[:12], err)
        eps = sb.load_results([res])
        self.assertEqual(len(eps), len(modes.split(",")))
        self.assertTrue(all(e["baseline_check_passed"] for e in eps))

    def test_baseline_command_reports_each_task(self):
        up, pinned = self.make_upstream()
        tasks = str(Path(self.dir) / "tasks")
        self.write_repo_pair(up, pinned)
        rc, out, err = run_main("baseline", "--tasks", tasks)
        self.assertEqual(rc, 0, err)
        self.assertIn("local-repo: pass", out)
        self.assertIn("1/1 pinned repo tasks pass", out)
        self.write_repo_pair_at(up, self.tip(up))
        rc, out, err = run_main("baseline", "--tasks", tasks)
        self.assertEqual(rc, 1)
        self.assertIn("local-repo: FAIL", out)
        self.assertIn("0/1 pinned repo tasks pass", out)
        # Only pinned repo tasks have a baseline.
        rc, _, err = run_main("baseline", "--tasks", str(sb.DEFAULT_TASKS))
        self.assertEqual(rc, 2)
        self.assertIn("no pinned repo tasks", err)

    def test_kind_filter_selects_cooperbench_pairs_of_the_task_set(self):
        coop = sb.load_pairs(sb.TASKSET, kind="cooperbench")
        repo = sb.load_pairs(sb.TASKSET, kind="repo")
        self.assertEqual(len(coop) + len(repo), len(TASKSET))
        self.assertTrue(coop and repo)
        self.assertEqual({p.kind for p in repo}, {"repo"})


@unittest.skipUnless(YONK, "yonk binary not built (cargo build -p yonk, or set YONK_BIN)")
class MockRun(Base):
    """The acceptance test of bead yonk-16b: the full mock run, offline, no keys."""

    def test_mock_run_of_every_pair_with_no_keys_matches_expectations_and_reports(self):
        res = Path(self.dir) / "mock.jsonl"
        rc, _, err = run_main("run", "--out", str(res), "--jobs", "4", "--check-expect",
                                          "--workdir", str(Path(self.dir) / "work"))
        self.assertEqual(rc, 0, err)
        self.assertIn("agent mock (no ANTHROPIC_API_KEY or OPENAI_API_KEY set", err)
        self.assertIn(f"all {2 * len(PAIRS)} episodes match", err)
        eps = sb.load_results([res])
        self.assertEqual(len(eps), 2 * len(PAIRS))
        self.assertTrue(all(e["agent"] == "mock" and e["mock"] for e in eps))
        s = sb.summarize(eps)
        for mode in sb.MODES:
            self.assertEqual(s[mode]["pairs"], len(PAIRS))
            self.assertEqual(s[mode]["tokens_episodes"], len(PAIRS))
        # Yonk never lands fewer tasks, never hits more conflicts, and never breaks
        # more merges than git on the same pair: a worse yonk row is a merge bug.
        by = {(e["pair"], e["mode"]): e for e in eps}
        for pid in PAIRS:
            g, y = by[(pid, "git")], by[(pid, "yonk")]
            with self.subTest(pid):
                self.assertGreaterEqual(y["tasks_merged"], g["tasks_merged"])
                self.assertLessEqual(y["conflicts"], g["conflicts"])
                self.assertLessEqual(y["broken_merges"], g["broken_merges"])
        report = sb.render_report(eps)
        self.assertIn("MOCK RUN", report)
        self.assertRegex(report, r"\| git \| %d \| \d+ / \d+ \| \d+ \| \d+ \| \d+ \| [\d.]+ / [\d.]+ \| ~[\d,]+ "
                         % len(PAIRS))
        self.assertEqual(len(re.findall(r"^\| [a-z]+-[a-z-]+ \| (git|yonk) \|", report, re.M)), 2 * len(PAIRS))


class TempWorkdirCleanup(Base):
    """Bead yonk-xjqk: `run` and `baseline` without --workdir make a `yonkbench-*` dir under the
    temp dir. It must be gone after a clean run and after every error exit, or the dirs pile up
    in /tmp on the shared swarm disk (one leaked per verify run before this fix)."""

    def setUp(self):
        super().setUp()
        self.tmp = Path(self.dir) / "tmp"
        self.tmp.mkdir()
        patcher = unittest.mock.patch.object(tempfile, "tempdir", str(self.tmp))
        patcher.start()
        self.addCleanup(patcher.stop)

    def leftovers(self):
        return sorted(p.name for p in self.tmp.iterdir())

    def run_git_mode(self, *extra):
        return run_main("run", "--dry-run", "--modes", "git", "--pair", "py-adjacent-additions",
                        "--out", str(Path(self.dir) / "r.jsonl"), *extra)

    def test_run_removes_its_workdir_after_a_clean_run(self):
        rc, _, err = self.run_git_mode()
        self.assertEqual(rc, 0, err)
        self.assertEqual(self.leftovers(), [])

    def test_keep_still_keeps_the_workdir(self):
        rc, _, err = self.run_git_mode("--keep")
        self.assertEqual(rc, 0, err)
        self.assertEqual(len(self.leftovers()), 1)
        self.assertTrue(self.leftovers()[0].startswith("yonkbench-"))

    def test_run_removes_its_workdir_after_an_argument_error(self):
        # The leak the swarm saw: --score-gate without yonk mode was checked after mkdtemp.
        rc, _, err = self.run_git_mode("--score-gate")
        self.assertEqual(rc, 2)
        self.assertIn("--score-gate", err)
        self.assertEqual(self.leftovers(), [])

    def test_run_removes_its_workdir_when_the_run_fails_midway(self):
        made = []

        def boom(cfg, pairs, jobs):
            made.append(cfg.workdir)
            self.assertTrue(cfg.workdir.is_dir())
            raise sb.BenchError("baseline blew up")

        with unittest.mock.patch.object(sb, "run_baselines", boom):
            rc, _, err = self.run_git_mode()
        self.assertEqual(rc, 2)
        self.assertIn("baseline blew up", err)
        self.assertEqual(len(made), 1)
        self.assertEqual(self.leftovers(), [])

    def test_run_removes_its_workdir_on_an_unexpected_exception(self):
        with unittest.mock.patch.object(sb, "run_baselines", side_effect=RuntimeError("bug")):
            with self.assertRaises(RuntimeError):
                self.run_git_mode()
        self.assertEqual(self.leftovers(), [])

    def test_run_removes_its_workdir_on_sigterm_and_restores_the_handler(self):
        import signal
        before = signal.getsignal(signal.SIGTERM)

        def killed(cfg, pairs, jobs):
            os.kill(os.getpid(), signal.SIGTERM)
            time.sleep(5)  # the handler raises before this returns
            self.fail("SIGTERM did not interrupt the run")

        with unittest.mock.patch.object(sb, "run_baselines", killed):
            with self.assertRaises(SystemExit) as cm:
                self.run_git_mode()
        self.assertEqual(cm.exception.code, 128 + signal.SIGTERM)
        self.assertEqual(self.leftovers(), [])
        self.assertIs(signal.getsignal(signal.SIGTERM), before)

    def test_baseline_removes_its_workdir_on_success_and_on_error(self):
        from types import SimpleNamespace
        pair = SimpleNamespace(id="pinned", repo={"rev": "abc123"}, check="true")
        with unittest.mock.patch.object(sb, "needs_baseline", return_value=True), \
                unittest.mock.patch.object(sb, "load_pairs", return_value=[pair]):
            ok = {pair.id: sb.Baseline(pair.id, True, 0.1)}
            with unittest.mock.patch.object(sb, "run_baselines", return_value=ok):
                rc, _, err = run_main("baseline")
            self.assertEqual(rc, 0, err)
            self.assertEqual(self.leftovers(), [])
            with unittest.mock.patch.object(sb, "run_baselines", side_effect=sb.BenchError("no git")):
                rc, _, err = run_main("baseline")
            self.assertEqual(rc, 2)
            self.assertEqual(self.leftovers(), [])


if __name__ == "__main__":
    unittest.main()


# --------------------------------------------------------------------------- heads-up (bead yonk-dff.28.7)

INTERFACE = {p.id: p for p in sb.load_pairs(sb.INTERFACE)}


def caller_and_changer(pair):
    """The interface pairs' two agents: the one that adds a caller (it has `headsup_edits`) and
    the one that changes the shared helper."""
    caller = next(a for a in pair.agents if a.headsup_edits)
    changer = next(a for a in pair.agents if a is not caller)
    return caller, changer


class HeadsupPairs(TaskSetBase):
    def test_interface_pairs_are_complete_and_cover_every_kind_of_change(self):
        self.assertGreaterEqual(len(INTERFACE), 6)
        self.assertEqual({p.language for p in INTERFACE.values()}, {"python", "go", "typescript"})
        self.assertFalse(set(INTERFACE) & (set(PAIRS) | set(TASKSET)), "an interface pair reuses a pair id")
        sources = " ".join(p.source for p in INTERFACE.values())
        for change in ("add a required argument", "rename", "change a return type", "remove a field",
                       "make a function async"):
            self.assertIn(f"({change})", sources)
        for p in INTERFACE.values():
            with self.subTest(p.id):
                self.assertEqual(p.kind, "cooperbench")
                self.assertEqual(p.category, "semantic-break")
                self.assertTrue(p.check)
                self.assertEqual(len(p.agents), 2)
                self.assertEqual(sum(1 for a in p.agents if a.headsup_edits), 1)
                self.assertTrue(all(a.edits for a in p.agents))
                self.assertEqual(set(p.expect), set(sb.VARIANTS))
                # The changer lands first, so its note reaches the caller before the caller's merge.
                caller, changer = caller_and_changer(p)
                self.assertLess(changer.fake_delay, caller.fake_delay)
                self.assertGreater(p.expect["yonk"]["broken_merges"], p.expect["yonk+headsup"]["broken_merges"])

    def test_each_agent_alone_passes_both_fail_together_and_the_adapted_caller_passes(self):
        for p in INTERFACE.values():
            with self.subTest(p.id):
                self.need_tool(p)
                caller, changer = caller_and_changer(p)
                self.assertTrue(self.check(p, self.checkout(p, "base")), "check fails on the base")
                for a in p.agents:
                    d = self.checkout(p, a.id)
                    sb.apply_edits(d, a.edits)
                    self.assertTrue(self.check(p, d), f"check fails after {a.id} alone")
                both = self.checkout(p, "both")
                sb.apply_edits(both, changer.edits)
                sb.apply_edits(both, caller.edits)
                self.assertFalse(self.check(p, both), "the pair does not break: it measures nothing")
                sb.apply_edits(both, caller.headsup_edits)
                self.assertTrue(self.check(p, both), "the caller's heads-up adaptation does not fix the break")

    def test_headsup_edits_are_validated(self):
        d = Path(self.dir) / "p"
        (d / "base").mkdir(parents=True)
        (d / "base" / "a.py").write_text("x = 1\n")
        agent = {"id": "a", "prompt": "p", "edits": [{"file": "a.py", "append": "y = 2\n"}]}
        caller = {**agent, "id": "b", "headsup_edits": [{"file": "a.py", "append": "z\n"}]}
        good = {"id": "p", "agents": [agent, caller],
                "expect": {"yonk+headsup": {"headsup_notes_delivered": 1, "broken_merges": 0}}}
        (d / "pair.json").write_text(json.dumps(good))
        self.assertEqual(sb.load_pair(d).agents[1].headsup_edits, [{"file": "a.py", "append": "z\n"}])
        for bad, msg in (({**good, "agents": [agent, {**agent, "id": "b", "headsup_edits": []}]}, "headsup_edits"),
                         ({**good, "expect": {"yonk+other": {}}}, "`expect`")):
            (d / "pair.json").write_text(json.dumps(bad))
            with self.assertRaises(sb.BenchError) as e:
                sb.load_pair(d)
            self.assertIn(msg, str(e.exception))


class HeadsupHooks(Base):
    CLAUDE = {"hooks": {
        "PreToolUse": [{"matcher": "Edit", "hooks": [{"type": "command", "command": "yonk dupes --from-hook"},
                                                     {"type": "command", "command": "yonk headsup --from-hook"}]}],
        "PostToolUse": [{"matcher": "Edit", "hooks": [{"type": "command", "command": "yonk headsup scan &"}]}],
        "UserPromptSubmit": [{"hooks": [{"type": "command", "command": "yonk headsup"}]}],
    }, "permissions": {"allow": ["Bash(yonk headsup)"]}}
    CURSOR = {"version": 1, "hooks": {"preToolUse": [{"command": "python3 .cursor/hooks/yonk-radar.py"},
                                                     {"command": "yonk headsup --from-hook"}]}}

    def test_parent_identity_does_not_override_worktree(self):
        with unittest.mock.patch.dict(os.environ, YONK_AGENT_ID="same", YONK_AGENT="same"):
            env = sb.make_env(Path(self.dir), None)
        self.assertNotIn("YONK_AGENT_ID", env)
        self.assertNotIn("YONK_AGENT", env)

    @unittest.skipUnless(YONK, "build yonk with cargo build -p yonk")
    def test_restored_init_hooks_count(self):
        root = Path(self.dir)
        env = sb.make_env(root, YONK)
        repo = root / "main"
        sb.git(root, env, "init", "-q", str(repo))
        sb.git(repo, env, "commit", "--allow-empty", "-qm", "base")
        sb.run(["yonk", "init", "--agent", "--harness", sb.AGENT_TEMPLATES["claude"]["harness"]], repo, env)
        sb.commit_all(repo, env, "install")
        sb.check_tracked_hooks(repo, env)
        self.assertEqual(sb.count_headsup_hooks(repo), 3)
        hooks = json.loads((repo / ".claude/settings.json").read_text())["hooks"]
        command = 'python3 "$CLAUDE_PROJECT_DIR/.claude/hooks/yonk-headsup.py"'
        for event, matcher in (("PostToolUse", "Edit|MultiEdit|Write"),
                               ("PreToolUse", "*"), ("UserPromptSubmit", None)):
            self.assertTrue(any(group.get("matcher") == matcher and
                                any(h.get("command") == command for h in group["hooks"])
                                for group in hooks[event]), event)

    def test_only_worktree_hooks_count(self):
        root = Path(self.dir)
        env = sb.make_env(root, None)
        main = root / "main"
        sb.git(root, env, "init", "-q", str(main))
        sb.git(main, env, "commit", "--allow-empty", "-qm", "base")
        (main / ".claude").mkdir()
        (main / ".claude/settings.json").write_text(json.dumps(self.CLAUDE))
        trees = {}
        for name, expected in (("before", 0), ("after", 3), ("another", 3)):
            trees[name] = root / name
            sb.git(main, env, "worktree", "add", "--detach", str(trees[name]))
            self.assertEqual(sb.headsup_hooks_seen(trees), expected)
            if name == "before":
                sb.commit_all(main, env, "install")

    def test_off_strips_only_the_headsup_hooks_and_counts_them(self):
        repo = Path(self.dir)
        for rel, doc in ((".claude/settings.json", self.CLAUDE), (".cursor/hooks.json", self.CURSOR)):
            (repo / rel).parent.mkdir(parents=True, exist_ok=True)
            (repo / rel).write_text(json.dumps(doc))
        (repo / ".mcp.json").write_text('{"hooks": {"x": [{"command": "yonk headsup"}]}}')  # not a hook dir
        self.assertEqual(sb.count_headsup_hooks(repo), 4)
        self.assertEqual(sb.strip_headsup_hooks(repo), 4)
        self.assertEqual(sb.count_headsup_hooks(repo), 0)
        claude = json.loads((repo / ".claude/settings.json").read_text())
        self.assertEqual(claude["hooks"], {"PreToolUse": [
            {"matcher": "Edit", "hooks": [{"type": "command", "command": "yonk dupes --from-hook"}]}]})
        self.assertEqual(claude["permissions"], self.CLAUDE["permissions"])
        cursor = json.loads((repo / ".cursor/hooks.json").read_text())
        self.assertEqual(cursor["hooks"]["preToolUse"], [{"command": "python3 .cursor/hooks/yonk-radar.py"}])
        self.assertIn("headsup", (repo / ".mcp.json").read_text())
        self.assertEqual(sb.strip_headsup_hooks(repo), 0)

    def test_queue_counts_skip_self_notes_and_bad_lines(self):
        q = Path(self.dir) / ".git" / "yonk" / "headsup"
        q.mkdir(parents=True)
        notes = [{"from_agent": "a", "to_agent": "b", "delivered": 5}, {"from_agent": "a", "to_agent": "b",
                                                                        "delivered": None},
                 {"from_agent": "a", "to_agent": "a", "delivered": 5}]
        (q / "b.jsonl").write_text("\n".join(json.dumps(n) for n in notes) + "\nnot json\n")
        self.assertEqual(sb.headsup_queue_counts(Path(self.dir)), {"queued": 2, "delivered": 1, "self": 1})
        self.assertEqual(sb.headsup_queue_counts(Path(self.dir) / "nope"), {"queued": 0, "delivered": 0, "self": 0})


class HeadsupCli(Base):
    def require_hooks(self, script):
        root = Path(self.dir)
        yonk = root / "yonk"
        yonk.write_text("#!/bin/sh\nset -e\n" + script)
        yonk.chmod(0o755)
        with unittest.mock.patch.object(sb, "run_agent") as agent:
            rc, _, err = run_main("run", "--agent", "claude", "--yonk", str(yonk),
                                  "--tasks", str(sb.INTERFACE), "--pair", "py-rename-helper",
                                  "--no-baseline", "--require-hooks", "--headsup", "on",
                                  "--out", str(root / "results.jsonl"))
            agent.assert_not_called()
        self.assertNotEqual(rc, 0)
        return err

    def test_require_hooks_stops_before_git_or_yonk_agents(self):
        self.assertIn("no heads-up hooks", self.require_hooks("exit 0"))

    def test_ignored_hook_files_fail_preflight(self):
        for ignored in (".claude/hooks/", ".claude/settings.local.json"):
            with self.subTest(ignored):
                err = self.require_hooks("""
mkdir -p .claude/hooks
touch .claude/hooks/yonk-headsup.py
echo '{"hooks":{"Edit":[{"command":"python3 .claude/hooks/yonk-headsup.py"}]}}' > .claude/settings.local.json
echo %s >> .gitignore
""" % ignored)
                self.assertIn("hook files missing from git index: " + ignored, err)

    def test_bad_headsup_arguments_exit_2(self):
        for argv, msg in ((["--headsup", "maybe"], "--headsup"), (["--headsup", "on", "--modes", "git"], "add yonk"),
                          (["--headsup", "on,on"], "--headsup")):
            with self.subTest(argv):
                rc, _, err = run_main("run", "--dry-run", "--tasks", str(sb.INTERFACE), *argv,
                                      "--out", str(Path(self.dir) / "x.jsonl"))
                self.assertEqual(rc, 2)
                self.assertIn(msg, err)

    def test_existing_reports_are_unchanged(self):
        # The published mock run renders exactly as before: no heads-up columns, rows by mode.
        report = sb.render_report(sb.load_results([sb.HERE / "results" / "mock-run.jsonl"]))
        self.assertNotIn("Heads-up", report)
        self.assertNotIn("yonk+headsup", report)
        self.assertIn(report, (sb.REPO_ROOT / "docs" / "YONKBENCH.md").read_text())

    def test_report_groups_headsup_episodes_in_their_own_row(self):
        base = {"schema": 1, "pair": "p", "kind": "cooperbench", "language": "python", "agent": "claude",
                "dry_run": False, "wall_seconds": 1.0, "tasks_total": 2, "tasks_merged": 2, "conflicts": 0,
                "retries": 0, "broken_merges": 1, "final_check_passed": False, "tasks": [],
                "tokens": {"input": 300, "output": 100}}
        eps = [{**base, "mode": "git"}, {**base, "mode": "yonk", "headsup": "off", "headsup_notes_delivered": 0},
               {**base, "mode": "yonk", "headsup": "on", "headsup_notes_delivered": 3, "broken_merges": 0,
                "tokens": {"input": 500, "output": 100}}]
        s = sb.summarize(eps)
        self.assertEqual(set(s), {"git", "yonk", "yonk+headsup"})
        self.assertEqual(s["yonk+headsup"]["tokens_per_task"], 300)
        self.assertIsNone(s["git"]["headsup_notes_delivered"])
        report = sb.render_report(eps)
        self.assertIn("| Heads-up notes delivered | Tokens / task |", report)
        self.assertNotIn("MOCK RUN", report)
        self.assertIn("| p | yonk+headsup | 2 / 2 | 0 | 0 | 0 | FAIL |", report)
        self.assertTrue(report.splitlines()[2].startswith("| git |") and report.splitlines()[2].endswith(
            " n/a | 200 |"))
        self.assertTrue(any(line.startswith("| yonk+headsup |") and line.endswith(" 3 | 300 |")
                            for line in report.splitlines()))


@unittest.skipUnless(YONK, "yonk binary not built (cargo build -p yonk, or set YONK_BIN)")
class HeadsupMockRun(Base):
    """The acceptance test of bead yonk-dff.28.7: the mock run of the interface-change pairs with
    heads-up off and on. In on mode the notes reach the caller (through the real `yonk headsup
    scan` and `yonk headsup`) and it adapts, so fewer merges break than with heads-up off."""

    def test_headsup_on_delivers_the_notes_and_breaks_fewer_merges_than_off(self):
        res = Path(self.dir) / "headsup.jsonl"
        rc, _, err = run_main("run", "--tasks", str(sb.INTERFACE), "--modes", "yonk", "--headsup", "off,on",
                              "--out", str(res), "--jobs", "4", "--check-expect",
                              "--workdir", str(Path(self.dir) / "work"))
        self.assertEqual(rc, 0, err)
        self.assertIn(f"all {2 * len(INTERFACE)} episodes match", err)
        eps = sb.load_results([res])
        by = {(e["pair"], sb.variant(e)): e for e in eps}
        for pid, pair in INTERFACE.items():
            off, on = by[(pid, "yonk")], by[(pid, "yonk+headsup")]
            caller, _ = caller_and_changer(pair)
            with self.subTest(pid):
                self.assertEqual((off["headsup"], on["headsup"]), ("off", "on"))
                self.assertEqual(off["headsup_notes_delivered"], 0)
                self.assertGreaterEqual(on["headsup_notes_delivered"], 1)
                task = next(t for t in on["tasks"] if t["id"] == caller.id)
                self.assertTrue(task["headsup_adapted"])
                self.assertGreaterEqual(task["headsup_notes"], 1)
                self.assertLess(on["broken_merges"], off["broken_merges"])
                self.assertTrue(on["final_check_passed"])
                # Reading the note and adapting costs the caller tokens; that is part of the measure.
                self.assertGreater(on["tokens"]["input"], off["tokens"]["input"])
        s = sb.summarize(eps)
        self.assertLess(s["yonk+headsup"]["broken_merges"], s["yonk"]["broken_merges"])
        self.assertGreaterEqual(s["yonk+headsup"]["headsup_notes_delivered"], len(INTERFACE))
        report = sb.render_report(eps)
        self.assertIn("MOCK RUN", report)
        self.assertRegex(report, r"\n\| yonk\+headsup \| %d \| " % len(INTERFACE))
        self.assertIn("| Heads-up notes delivered | Tokens / task |", report)
