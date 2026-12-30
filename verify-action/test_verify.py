"""Tests for verify.py, action.yml, verify.sh and its guide.

    python3 -m unittest discover -s verify-action

They run the real scripts as the Action and a shell do, with a fake `yonk` and servers on
127.0.0.1; nothing leaves the machine. With YONK_BIN set to a built `yonk`, one
test also checks the real program's plan and report.
"""

import itertools
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "verify.py")
sys.dont_write_bytecode = True
sys.path.insert(0, HERE)
import verify  # noqa: E402
import verify_ci  # noqa: E402

SHELL = os.path.join(HERE, "verify.sh")
GUIDE = os.path.join(HERE, "../docs/guides/verify-any-ci.md")

TOKEN = "s3cret%0Atoken"
YONK_BIN = os.environ.get("YONK_BIN", "")
LEARN_REPORT = {
    "schema": "yonk/verify-learn",
    "schema_version": 1,
    "mode": "selected",
    "missed": [{"id": "b.test.ts", "runner": "jest", "dir": "."}],
}

# Logs its arguments and environment, then answers from FAKE_* variables.
FAKE_YONK = """#!/bin/sh
printf '%s\\n' "$*" >> "$FAKE_LOG"
env >> "$FAKE_LOG.env"
case "$*" in
  *--learn*)
    while [ $# -gt 0 ] && [ "$1" != --report ]; do shift; done
    [ $# -eq 0 ] || printf '%s' "$FAKE_REPORT" > "$2"
    exit "${FAKE_EXIT:-0}" ;;
  *--json*)
    printf '%s' "$FAKE_PLAN"
    exit "${FAKE_PLAN_EXIT:-0}" ;;
esac
exit "${FAKE_EXIT:-0}"
"""


def plan(mode="selected", selected=1, total=4, **more):
    doc = {"base": "b" * 40, "head": "worktree", "mode": mode, "reason": None}
    return json.dumps({**doc, "selected": selected, "total_tests": total, **more})


def clean_env(**more):
    """This environment without anything that could reach a real job or proxy."""
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("GITHUB_", "VERIFY_", "GIT_", "RUNNER_", "CI_", "GITLAB_", "BUILDKITE"))
        and not k.lower().endswith("_proxy")
    }
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    for who in ("AUTHOR", "COMMITTER"):
        env.update({"GIT_%s_NAME" % who: "t", "GIT_%s_EMAIL" % who: "t@t"})
    env.update(more)
    return env


def git(repo, *args):
    p = subprocess.run(["git", "-C", repo, *args], check=True, env=clean_env(), capture_output=True)
    return p.stdout.decode().strip()


def commit(repo, name):
    with open(os.path.join(repo, name + ".txt"), "w") as fh:
        fh.write(name)
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "-m", name)
    return git(repo, "rev-parse", "HEAD")


def sha_where(sampled, percent="5"):
    """A commit hash that is, or isn't, in the sample."""
    return next(
        sha
        for sha in ("%040x" % n for n in itertools.count(1))
        if verify.in_sample(sha, percent) == sampled
    )


class Server:
    """Answers with `answers[repo]` or `answer`: (status, body, headers)."""

    def __init__(self, answer=(200, b"{}", {}), answers=None):
        self.requests = seen = []

        class Handler(BaseHTTPRequestHandler):
            def handle_any(self):
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length)
                seen.append((self.command, self.path, dict(self.headers), body))
                repo = self.path.rpartition("=")[2]
                status, text, headers = (answers or {}).get(repo, answer)
                self.send_response(status)
                for name, value in headers.items():
                    self.send_header(name, value)
                self.end_headers()
                try:
                    if text == "drip":  # each read is quick, the whole is not
                        for _ in range(40):
                            self.wfile.write(b" ")
                            self.wfile.flush()
                            time.sleep(0.25)
                        text = b'{"mode":"select"}'
                    self.wfile.write(text)
                except OSError:
                    pass

            do_GET = do_POST = handle_any

            def log_message(self, *args):
                pass

        self.http = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.http.daemon_threads = True
        self.http.block_on_close = False
        self.url = "http://127.0.0.1:%d" % self.http.server_port
        threading.Thread(target=self.http.serve_forever, args=(0.02,), daemon=True).start()

    def close(self):
        self.http.shutdown()
        self.http.server_close()


class Case(unittest.TestCase):
    def setUp(self):
        self.tmp = os.path.realpath(tempfile.mkdtemp(prefix="yonk-verify-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.yonk = os.path.join(self.tmp, "yonk")
        with open(self.yonk, "w") as fh:
            fh.write(FAKE_YONK)
        os.chmod(self.yonk, 0o755)
        self.repo = os.path.join(self.tmp, "repo")
        git(self.tmp, "init", "-q", "-b", "main", self.repo)
        self.first = commit(self.repo, "one")
        self.second = commit(self.repo, "two")

    def server(self, *args, **kwargs):
        server = Server(*args, **kwargs)
        self.addCleanup(server.close)
        return server

    def event(self, name="pull_request", sha=None, fork=False, private=True, **more):
        repository = {"full_name": "acme/app", "default_branch": "main"}
        if private is not None:
            repository["private"] = private
        event = {"repository": repository}
        if name == "pull_request":
            event["pull_request"] = {
                "number": 7,
                "head": {
                    "sha": sha or sha_where(False),
                    "repo": {"full_name": "eve/app" if fork else "acme/app"},
                },
                "base": {"sha": self.first, "ref": "main"},
            }
        elif name == "merge_group":
            event["merge_group"] = {"base_sha": self.first}
        elif name == "push":
            event["before"] = self.first
        event.update(more)
        return name, event

    def step(self, step, event, cwd=None, **env):
        """Run one step. Returns (exit code, log, outputs, scratch directory)."""
        name, doc = event
        scratch = tempfile.mkdtemp(dir=self.tmp)
        paths = {k: os.path.join(scratch, k) for k in ("event", "output", "log")}
        with open(paths["event"], "w") as fh:
            json.dump(doc, fh)
        base = clean_env(
            GITHUB_EVENT_NAME=name,
            GITHUB_EVENT_PATH=paths["event"],
            GITHUB_OUTPUT=paths["output"],
            GITHUB_REPOSITORY="acme/app",
            GITHUB_SHA="e" * 40,
            RUNNER_TEMP=scratch,
            FAKE_LOG=paths["log"],
            FAKE_REPORT=json.dumps(LEARN_REPORT),
            FAKE_PLAN=plan(),
        )
        if step == "run":
            base["VERIFY_YONK"] = self.yonk
        elif step == "decide":
            base["VERIFY_SAMPLE"] = "5"
        base.update(env)
        p = subprocess.run(
            [sys.executable, "-I", SCRIPT, step],
            cwd=cwd or self.repo,
            env=base,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            timeout=60,
        )
        outputs = {}
        if os.path.exists(paths["output"]):
            with open(paths["output"]) as fh:
                outputs = dict(line.rstrip("\n").split("=", 1) for line in fh)
        return p.returncode, p.stdout.decode(), outputs, scratch

    def script(self, *flags, cwd=None, **env):
        """Run verify.sh. Returns (exit code, log, scratch directory)."""
        scratch = tempfile.mkdtemp(dir=self.tmp)
        base = clean_env(
            TMPDIR=scratch,
            FAKE_LOG=os.path.join(scratch, "log"),
            FAKE_REPORT=json.dumps(LEARN_REPORT),
            FAKE_PLAN=plan(),
        )
        base.update(env)
        p = subprocess.run(
            ["sh", SHELL, "--yonk", self.yonk, *flags],
            cwd=cwd or self.repo,
            env=base,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            timeout=60,
        )
        return p.returncode, p.stdout.decode(), scratch

    def ran(self, scratch):
        """The arguments of each `yonk` call."""
        path = os.path.join(scratch, "log")
        if not os.path.exists(path):
            return []
        with open(path) as fh:
            return fh.read().splitlines()

    def head_where(self, sampled):
        """A copy of the repository whose HEAD is, or isn't, in the sample."""
        repo = os.path.join(self.tmp, "sampled" if sampled else "unsampled")
        git(self.tmp, "clone", "-q", self.repo, repo)
        for n in itertools.count():
            git(repo, "commit", "-q", "--amend", "-m", "two %d" % n)
            sha = git(repo, "rev-parse", "HEAD")
            if verify.in_sample(sha, "5") == sampled:
                return repo, sha

    def assert_no_token(self, log):
        shown = [line for line in log.splitlines() if not line.startswith("::add-mask::")]
        self.assertNotIn(TOKEN, "\n".join(shown))


class ModeTable(Case):
    def test_every_combination(self):
        """Event x input x sample x server answer: the mode and tests_skipped."""
        answers = {
            "none": None,
            "select": (200, b'{"mode":"select"}', {}),
            "learn": (200, b'{"mode":"learn"}', {}),
            "500": (500, b'{"mode":"select"}', {}),
            "201": (201, b'{"mode":"select"}', {}),
            "drip": (200, "drip", {}),
            "not-json": (200, b"select", {}),
            "list": (200, b'["select"]', {}),
            "unknown": (200, b'{"mode":"SELECT"}', {}),
            "not-text": (200, b'{"mode":["select"]}', {}),
            "long": (200, b'{"mode":"select"}' + b" " * 70000, {}),
            "down": None,
        }
        server = self.server(answers={"acme/" + k: v for k, v in answers.items() if v})
        down = Server()
        down.close()

        repos = {sampled: self.head_where(sampled) for sampled in (False, True)}

        def github(row):
            name, given, sampled, answer = row
            repo, sha = repos[sampled]
            env = {"VERIFY_MODE": given, "GITHUB_REPOSITORY": "acme/" + answer}
            if answer != "none":
                url = down.url if answer == "down" else server.url
                env.update(VERIFY_SERVER=url, VERIFY_TOKEN=TOKEN)
            event = self.event(name, sha=sha)
            start = time.monotonic()
            code, log, out, _ = self.step("decide", event, cwd=repo, **env)
            seconds = time.monotonic() - start
            _, _, ran, scratch = self.step("run", event, cwd=repo, VERIFY_MODE=out["mode"])
            return code, log, ran["mode"], ran["tests-skipped"], self.ran(scratch), seconds

        def script(row):
            name, given, sampled, answer = row
            repo, sha = repos[sampled]
            flags = ["--event", name, "--mode", given, "--sample", "5"]
            flags += ["--base", self.first, "--head", sha, "--repo", "acme/" + answer]
            env = {}
            if answer != "none":
                flags += ["--server", down.url if answer == "down" else server.url]
                env["VERIFY_TOKEN"] = TOKEN
            start = time.monotonic()
            code, log, scratch = self.script(*flags, cwd=repo, **env)
            seconds = time.monotonic() - start
            ran = self.ran(scratch)
            mode = "learn" if "--learn" in ran[0] else "select"
            skipped = str(mode == "select").lower()
            return code, log, mode, skipped, ran, seconds

        rows = list(
            itertools.product(
                ("pull_request", "push", "merge_group", "workflow_dispatch"),
                ("learn", "select", "", "Select"),
                (False, True),
                answers,
            )
        )
        with ThreadPoolExecutor(min(8, (os.cpu_count() or 2) + 1)) as pool:
            results = list(pool.map(lambda row: (row, github(row), script(row)), rows))
        selected = set()
        for row, *both in results:
            name, given, sampled, answer = row
            asks = (name, given, sampled) == ("pull_request", "select", False)
            want = "select" if asks and answer in ("none", "select") else "learn"
            for entry, (code, log, mode, skipped, ran, seconds) in zip(("github", "script"), both):
                with self.subTest(row=row, entry=entry):
                    self.assertEqual((code, mode), (0, want), log)
                    self.assertEqual(skipped, str(want == "select").lower())
                    self.assertEqual("--json" in ran[0], want == "select", ran)
                    self.assertIn("%s mode (" % want, log + both[0][1])
                    self.assertEqual("`mode` must be" in log, given not in ("learn", "select"), log)
                    failed = asks and answer not in ("none", "select", "learn")
                    self.assertEqual("could not get the mode" in log, failed, log)
                    self.assertLess(seconds, 25)
                    self.assert_no_token(log)
                    if entry == "script":
                        self.assertNotIn("::", log)
                        self.assertNotIn(TOKEN, log)
                    if want == "select":
                        selected.add((row, entry))
        self.assertEqual(len(selected), 4)
        # The server is only asked when its answer matters, by both alike.
        asked = [r[1] for r in server.requests if r[0] == "GET"]
        want = ["/api/v1/ci/mode?repo=acme/" + k for k, v in answers.items() if v]
        self.assertEqual(sorted(asked), sorted(want * 2))
        # The script also sends each report; `tests_skipped` is what happened.
        sent = [json.loads(r[3]) for r in server.requests if r[0] == "POST"]
        self.assertEqual(len(sent), 4 * 4 * 2 * (len(answers) - 2))
        skipped = [(r["repo"], r["event"]) for r in sent if r["tests_skipped"]]
        self.assertEqual(skipped, [("acme/select", "pull_request")])

    def test_sample(self):
        for percent, want in (("0", "select"), ("100", "learn")):
            for n in range(1, 4):
                out = self.step(
                    "decide", self.event(sha="%040x" % n), VERIFY_MODE="select", VERIFY_SAMPLE=percent
                )[2]
                self.assertEqual(out["mode"], want)
        for percent in ("", "-1", "101", "5%", "2.5", "\u0665"):
            _, log, out, _ = self.step(
                "decide", self.event(), VERIFY_MODE="select", VERIFY_SAMPLE=percent
            )
            self.assertEqual(out["mode"], "learn", percent)
            self.assertIn("::warning", log)

    def test_sample_is_a_stable_share_of_the_commits(self):
        shas = ["%040x" % n for n in range(4000)]
        five = {s for s in shas if verify.in_sample(s, "5")}
        self.assertEqual(five, {s for s in shas if verify.in_sample(s, "5")})
        self.assertTrue(120 < len(five) < 280, len(five))
        self.assertLess(five, {s for s in shas if verify.in_sample(s, "20")})
        self.assertTrue(verify.in_sample(None, "0"))
        self.assertTrue(verify.in_sample("", "0"))

    def test_an_unreadable_event_learns(self):
        out = self.step(
            "decide", self.event(), VERIFY_MODE="select", GITHUB_EVENT_PATH="/nonexistent"
        )[2]
        self.assertEqual(out["mode"], "learn")


class Http(Case):
    def upload(self, event, server, report=None, **env):
        path = os.path.join(self.tmp, "report.json")
        with open(path, "w") as fh:
            json.dump(LEARN_REPORT if report is None else report, fh)
        env = {"VERIFY_SERVER": server, "VERIFY_TOKEN": TOKEN, "VERIFY_REPORT": path, **env}
        code, log, _, _ = self.step("upload", event, **env)
        self.assertEqual(code, 0, log)
        self.assert_no_token(log)
        return log

    def test_mode_request(self):
        server = self.server((200, b'{"mode":"select"}', {}))
        _, log, out, _ = self.step(
            "decide",
            self.event(),
            VERIFY_MODE="select",
            VERIFY_SERVER=server.url + "/",
            VERIFY_TOKEN=TOKEN + "\n",
        )
        self.assertEqual(out["mode"], "select")
        [(method, path, headers, body)] = server.requests
        self.assertEqual((method, path, body), ("GET", "/api/v1/ci/mode?repo=acme/app", b""))
        self.assertEqual(headers["Authorization"], "Bearer " + TOKEN)
        # `%` is escaped, or the runner would mask another text.
        self.assertEqual(log.splitlines()[0], "::add-mask::" + TOKEN.replace("%", "%25"))
        self.assert_no_token(log)

    def test_report_of_a_learn_and_a_select_run(self):
        for mode, skipped in (("learn", False), ("select", True)):
            with self.subTest(mode=mode):
                event = self.event()
                _, _, out, _ = self.step("run", event, VERIFY_MODE=mode)
                with open(out["report"]) as fh:
                    report = json.load(fh)
                server = self.server()
                log = self.upload(
                    event, server.url, report, VERIFY_TESTS_SKIPPED=out["tests-skipped"]
                )
                self.assertNotIn("::warning", log)
                [(method, path, headers, body)] = server.requests
                self.assertEqual((method, path), ("POST", "/api/v1/ci/reports"))
                self.assertEqual(headers["Authorization"], "Bearer " + TOKEN)
                self.assertEqual(headers["Content-Type"], "application/json")
                self.assertNotIn(TOKEN.encode(), body)
                ours = {
                    "repo": "acme/app",
                    "pr": 7,
                    "commit": sha_where(False),
                    "event": "pull_request",
                    "private": True,
                    "tests_skipped": skipped,
                }
                self.assertEqual(json.loads(body), {**report, **ours})

    def test_our_keys_win_and_private_is_never_guessed(self):
        for private in (True, False, None, "yes"):
            server = self.server()
            report = {**LEARN_REPORT, "repo": "x/y", "tests_skipped": True}
            self.upload(self.event("push", private=private), server.url, report)
            body = json.loads(server.requests[0][3])
            want = {"repo": "acme/app", "commit": "e" * 40, "event": "push", "tests_skipped": False}
            if isinstance(private, bool):
                want["private"] = private
            self.assertEqual(body, {**LEARN_REPORT, **want})

    def test_redirects_are_refused(self):
        target = self.server((200, b'{"mode":"select"}', {}))
        for status in (301, 302, 303, 307, 308):
            server = self.server((status, b"", {"Location": target.url + "/x"}))
            _, log, out, _ = self.step(
                "decide",
                self.event(),
                VERIFY_MODE="select",
                VERIFY_SERVER=server.url,
                VERIFY_TOKEN=TOKEN,
            )
            self.assertEqual(out["mode"], "learn")
            self.assertIn("HTTP %d" % status, log)
            self.assertIn("HTTP %d" % status, self.upload(self.event(), server.url))
            self.assertEqual(len(server.requests), 2)
        self.assertEqual(target.requests, [])

    def test_a_failed_upload_is_one_warning(self):
        down = Server()
        down.close()
        # The server's own text stays out of the log.
        broken = self.server((500, TOKEN.encode(), {}))
        for url in (down.url, broken.url, "http://example.com"):
            self.assertEqual(self.upload(self.event(), url).count("::warning"), 1)
        for env in ({"VERIFY_REPORT": "/nonexistent"}, {"VERIFY_TOKEN": ""}):
            server = self.server()
            self.assertEqual(self.upload(self.event(), server.url, **env).count("::warning"), 1)
            self.assertEqual(server.requests, [])

    def test_forks_make_no_request_and_no_warning(self):
        server = self.server((200, b'{"mode":"select"}', {}))
        deleted = self.event()
        deleted[1]["pull_request"]["head"]["repo"] = None
        for event in (self.event(fork=True), deleted):
            _, log, out, _ = self.step(
                "decide", event, VERIFY_MODE="select", VERIFY_SERVER=server.url
            )
            self.assertEqual(out["mode"], "learn")
            self.assertNotIn("::warning", log)
            self.assertEqual(self.upload(event, server.url, VERIFY_TOKEN=""), "")
        self.assertEqual(server.requests, [])

    def test_no_token_learns_with_a_warning(self):
        server = self.server((200, b'{"mode":"select"}', {}))
        for token in ("", "two words", "a\nb"):
            _, log, out, _ = self.step(
                "decide",
                self.event(),
                VERIFY_MODE="select",
                VERIFY_SERVER=server.url,
                VERIFY_TOKEN=token,
            )
            self.assertEqual(out["mode"], "learn")
            self.assertIn("::warning", log)
        self.assertEqual(server.requests, [])

    def test_no_server_sends_nothing(self):
        self.assertNotIn("::warning", self.upload(self.event(), ""))

    def test_urls(self):
        for url in (
            "https://ci.example.com",
            "https://ci.example.com:8443/yonk",
            "http://localhost:80",
            "http://127.0.0.1:1",
            "http://[::1]:8787",
        ):
            self.assertEqual(verify.server_url(url + "/"), url)
        for url in (
            "",
            "ci.example.com",
            "http://example.com",
            "http://localhost@evil.com",
            "http://localhost.evil.com",
            "http://localhost:80@evil.com",
            "https://user:pass@example.com",
            "https://example.com:99999",
            "https://example.com:x",
            "https://example.com:0",
            "https://example.com?x",
            "https://example.com/#",
            "https://example.com\\@evil.com",
            "https://exam\nple.com",
            "https://",
            "https://[::1",
            "ftp://localhost",
            "file:///etc/passwd",
        ):
            self.assertIsNone(verify.server_url(url), url)


class Run(Case):
    def test_learn(self):
        code, _, out, scratch = self.step("run", self.event())
        self.assertEqual(code, 0)
        self.assertEqual((out["mode"], out["tests-skipped"]), ("learn", "false"))
        self.assertTrue(out["report"].startswith(scratch), "outside the repository")
        want = "verify --learn --base %s --report %s" % (self.first, out["report"])
        self.assertEqual(self.ran(scratch), [want])
        self.assertEqual(git(self.repo, "status", "--porcelain"), "")

    def test_select_report_has_the_fields_of_a_learn_report(self):
        _, _, out, scratch = self.step("run", self.event(), VERIFY_MODE="select")
        verify_base = "verify --base " + self.first
        self.assertEqual(self.ran(scratch), [verify_base + " --json", verify_base])
        with open(out["report"]) as fh:
            report = json.load(fh)
        with open(os.path.join(HERE, "../schemas/files/verify-learn.schema.json")) as fh:
            self.assertEqual(sorted(report), sorted(json.load(fh)["required"]))
        self.assertEqual(report["head"], self.second)
        self.assertEqual((report["selected"], report["total_tests"]), (1, 4))
        self.assertEqual((report["missed"], report["flaky"]), ([], []))
        self.assertEqual(report["yonk_seconds"], report["slower_seconds"])
        self.assertGreaterEqual(report["selected_seconds"], 0)

    def test_tests_skipped_only_if_the_plan_leaves_tests_out(self):
        for doc, want in (
            (plan("selected", 1, 4), "true"),
            (plan("none", 0, 4), "true"),
            (plan("full", 4, 4, reason="x"), "false"),
            (plan("selected", 4, 4), "false"),
            (plan("none", 0, 0), "false"),
        ):
            out = self.step("run", self.event(), VERIFY_MODE="select", FAKE_PLAN=doc)[2]
            self.assertEqual((out["mode"], out["tests-skipped"]), ("select", want), doc)

    def test_an_unusable_plan_runs_every_test(self):
        broken = [
            {"FAKE_PLAN_EXIT": "1"},
            {"FAKE_PLAN": "oops"},
            {"FAKE_PLAN": "[]"},
            {"FAKE_PLAN": plan("other")},
            {"FAKE_PLAN": plan(selected="1")},
            {"FAKE_PLAN": plan(total=True)},
            {"FAKE_PLAN": plan(total=-1)},
            {"FAKE_PLAN": plan(reason=3)},
        ]
        for env in broken:
            code, log, out, scratch = self.step("run", self.event(), VERIFY_MODE="select", **env)
            self.assertEqual((code, out["mode"], out["tests-skipped"]), (0, "learn", "false"), env)
            self.assertIn("--learn", self.ran(scratch)[1])
            self.assertIn("::warning", log)

    def test_failing_tests_fail_the_step_and_keep_the_report(self):
        for mode in ("learn", "select"):
            for given, want in (("1", 1), ("3", 3)):
                code, _, out, _ = self.step("run", self.event(), VERIFY_MODE=mode, FAKE_EXIT=given)
                self.assertEqual((code, out["mode"]), (want, mode))
                self.assertTrue(os.path.isfile(out["report"]))

    def test_a_killed_or_missing_yonk_fails_the_step(self):
        with open(self.yonk, "w") as fh:
            fh.write("#!/bin/sh\nkill -9 $$\n")
        code, _, out, _ = self.step("run", self.event())
        self.assertEqual(code, 1)
        self.assertNotIn("report", out)
        for mode in ("learn", "select"):
            code, log, _, _ = self.step(
                "run", self.event(), VERIFY_MODE=mode, VERIFY_YONK="/nonexistent"
            )
            self.assertEqual(code, 1)
            self.assertIn("::error", log)

    def test_the_tests_get_no_token(self):
        for mode in ("learn", "select"):
            env = {"VERIFY_TOKEN": TOKEN, "VERIFY_SERVER": "https://example.com"}
            _, _, _, scratch = self.step("run", self.event(), VERIFY_MODE=mode, **env)
            with open(os.path.join(scratch, "log.env")) as fh:
                seen = fh.read()
            self.assertIn("GITHUB_EVENT_NAME=pull_request", seen)
            self.assertNotIn(TOKEN, seen)
            self.assertNotIn("VERIFY_", seen)

    def base(self, event, cwd=None):
        code, log, out, scratch = self.step("run", event, cwd=cwd)
        if "no commit to compare with" in log:
            # Every test runs, and nothing is reported.
            self.assertEqual(code, 0, log)
            self.assertEqual((out["mode"], out["tests-skipped"]), ("learn", "false"))
            self.assertNotIn("report", out)
            self.assertEqual(self.ran(scratch), ["verify --learn --base HEAD"])
            return None
        return self.ran(scratch)[0].split()[3]

    def test_base_of_each_event(self):
        third = commit(self.repo, "three")
        # As on GitHub: main is at HEAD after the push.
        git(self.repo, "update-ref", "refs/remotes/origin/main", third)
        zero = "0" * 40
        self.assertEqual(self.base(self.event("push")), self.first)
        self.assertEqual(self.base(self.event("push", before=zero)), self.second)
        self.assertEqual(self.base(self.event("push", before="d" * 40)), self.second)
        self.assertEqual(self.base(self.event("push", before="--help")), self.second)
        self.assertEqual(self.base(self.event("workflow_dispatch")), self.second)
        self.assertEqual(self.base(self.event("merge_group")), self.first)
        self.assertEqual(self.base(self.event("merge_group", merge_group={})), self.second)
        # A new branch, compared with where it left main.
        git(self.repo, "update-ref", "refs/remotes/origin/main", self.first)
        self.assertEqual(self.base(self.event("push", before=zero)), self.first)

    def test_base_of_a_pull_request(self):
        event = self.event()
        self.assertEqual(self.base(event), self.first)
        event[1]["pull_request"]["base"]["sha"] = "d" * 40
        # Never HEAD^1, which could be the pull request's own commit.
        self.assertIsNone(self.base(event))
        git(self.repo, "update-ref", "refs/remotes/origin/main", self.first)
        self.assertEqual(self.base(event), self.first)

    def test_shallow_clone(self):
        clone = os.path.join(self.tmp, "clone")
        git(self.tmp, "clone", "-q", "--depth", "1", "file://" + self.repo, clone)
        self.assertEqual(self.base(self.event(), cwd=clone), self.first)

    @unittest.skipUnless(YONK_BIN, "YONK_BIN is not set")
    def test_with_the_real_yonk(self):
        repo = os.path.join(self.tmp, "py")
        git(self.tmp, "init", "-q", "-b", "main", repo)
        files = {
            "a.py": "def a():\n    return 1\n",
            "b.py": "def b():\n    return 1\n",
            "test_a.py": "from a import a\n\n\ndef test_a():\n    assert a()\n",
            "test_b.py": "from b import b\n\n\ndef test_b():\n    assert b()\n",
        }
        for name, text in files.items():
            with open(os.path.join(repo, name), "w") as fh:
                fh.write(text)
        base = commit(repo, "base")
        with open(os.path.join(repo, "a.py"), "w") as fh:
            fh.write("def a():\n    return 2\n")
        git(repo, "commit", "-qam", "change")
        # A stand-in, as pytest may not be installed.
        bin_dir = os.path.join(self.tmp, "bin")
        os.mkdir(bin_dir)
        with open(os.path.join(bin_dir, "pytest"), "w") as fh:
            fh.write("#!/bin/sh\nexit 0\n")
        os.chmod(os.path.join(bin_dir, "pytest"), 0o755)
        path = bin_dir + os.pathsep + os.environ["PATH"]
        event = self.event("pull_request")
        event[1]["pull_request"]["base"]["sha"] = base
        keys = []
        for mode, skipped in (("learn", "false"), ("select", "true")):
            code, log, out, _ = self.step(
                "run", event, cwd=repo, VERIFY_MODE=mode, VERIFY_YONK=YONK_BIN, PATH=path
            )
            self.assertEqual((code, out["mode"], out["tests-skipped"]), (0, mode, skipped), log)
            with open(out["report"]) as fh:
                report = json.load(fh)
            keys.append(sorted(report))
            self.assertEqual((report["selected"], report["total_tests"]), (1, 2), log)
            self.assertEqual(report["base"], base)
        self.assertEqual(keys[0], keys[1])
        report = os.path.join(self.tmp, "report.json")
        flags = ["--yonk", YONK_BIN, "--event", "pull_request", "--mode", "select"]
        flags += ["--sample", "0", "--base", base, "--report", report]
        code, log, _ = self.script(*flags, cwd=repo, PATH=path)
        self.assertEqual(code, 0, log)
        with open(report) as fh:
            self.assertEqual(json.load(fh)["selected"], 1, log)
        # Without a base, the real program still runs every test.
        code, log, _ = self.script("--yonk", YONK_BIN, "--base", "nope", cwd=repo, PATH=path)
        self.assertEqual(code, 0, log)
        self.assertIn("no commit to compare with", log)


class Script(Case):
    """verify.sh with flags, and with GitLab's and Buildkite's variables."""

    def setUp(self):
        super().setUp()
        git(self.repo, "update-ref", "refs/remotes/origin/main", self.first)

    def gitlab(self, **more):
        env = {
            "GITLAB_CI": "true",
            "CI_PIPELINE_SOURCE": "merge_request_event",
            "CI_MERGE_REQUEST_IID": "7",
            "CI_MERGE_REQUEST_EVENT_TYPE": "detached",
            "CI_MERGE_REQUEST_DIFF_BASE_SHA": self.first,
            "CI_MERGE_REQUEST_TARGET_BRANCH_SHA": "",
            "CI_MERGE_REQUEST_TARGET_BRANCH_NAME": "main",
            "CI_MERGE_REQUEST_PROJECT_PATH": "acme/app",
            "CI_MERGE_REQUEST_SOURCE_PROJECT_PATH": "acme/app",
            "CI_PROJECT_PATH": "acme/app",
            "CI_PROJECT_VISIBILITY": "internal",
            "CI_DEFAULT_BRANCH": "main",
            "CI_COMMIT_SHA": self.second,
            "CI_COMMIT_BEFORE_SHA": "0" * 40,
        }
        return {**env, **more}

    def buildkite(self, **more):
        env = {
            "BUILDKITE": "true",
            "BUILDKITE_PULL_REQUEST": "7",
            "BUILDKITE_PULL_REQUEST_BASE_BRANCH": "main",
            "BUILDKITE_PULL_REQUEST_REPO": "git://github.com/acme/app.git",
            "BUILDKITE_REPO": "git@github.com:acme/app.git",
            "BUILDKITE_COMMIT": self.second,
            "BUILDKITE_PIPELINE_DEFAULT_BRANCH": "main",
            "BUILDKITE_SOURCE": "webhook",
        }
        return {**env, **more}

    def select(self, env, *flags):
        """Run in select mode with a server that agrees. Returns (the mode that
        ran, the reports sent, the number of mode requests, the base, the log)."""
        server = self.server((200, b'{"mode":"select"}', {}))
        flags = ["--server", server.url, "--sample", "0", *flags]
        code, log, scratch = self.script(*flags, VERIFY_MODE="select", VERIFY_TOKEN=TOKEN, **env)
        self.assertEqual(code, 0, log)
        self.assertNotIn(TOKEN, log)
        ran = self.ran(scratch)
        sent = [json.loads(r[3]) for r in server.requests if r[0] == "POST"]
        asked = len(server.requests) - len(sent)
        mode = "learn" if "--learn" in ran[0] else "select"
        return mode, sent, asked, ran[0].split()[3 if mode == "learn" else 2], log

    def test_a_merge_request_and_a_pull_request(self):
        for env, private in ((self.gitlab(), True), (self.buildkite(), None)):
            mode, [report], asked, base, log = self.select(env)
            self.assertEqual((mode, asked, base), ("select", 1, self.first), log)
            want = {
                "repo": "acme/app",
                "pr": 7,
                "commit": self.second,
                "event": "pull_request",
                "tests_skipped": True,
            }
            self.assertEqual({k: report[k] for k in want}, want, log)
            self.assertEqual(report.get("private"), private)

    def test_merged_results_compare_with_the_target_branch(self):
        third = commit(self.repo, "three")
        env = self.gitlab(
            CI_MERGE_REQUEST_EVENT_TYPE="merged_result",
            CI_MERGE_REQUEST_TARGET_BRANCH_SHA=self.second,
            CI_MERGE_REQUEST_SOURCE_BRANCH_SHA=self.second,
            CI_COMMIT_SHA=third,
        )
        mode, [report], _, base, log = self.select(env)
        self.assertEqual((mode, base, report["commit"]), ("select", self.second, self.second), log)

    def test_what_never_skips(self):
        push = {"CI_PIPELINE_SOURCE": "push", "CI_MERGE_REQUEST_IID": ""}
        push["CI_COMMIT_BEFORE_SHA"] = self.first
        rows = [
            (self.gitlab(CI_MERGE_REQUEST_EVENT_TYPE="merge_train"), "merge_group"),
            (self.gitlab(CI_MERGE_REQUEST_EVENT_TYPE="something_new"), "manual"),
            (self.gitlab(**push), "push"),
            (self.gitlab(**{**push, "CI_PIPELINE_SOURCE": "schedule"}), "manual"),
            (self.buildkite(BUILDKITE_MERGE_QUEUE_BASE_COMMIT=self.first), "merge_group"),
            (self.buildkite(BUILDKITE_PULL_REQUEST="false"), "push"),
            (self.buildkite(BUILDKITE_PULL_REQUEST="false", BUILDKITE_SOURCE="ui"), "manual"),
        ]
        for env, event in rows:
            mode, [report], asked, _, log = self.select(env)
            self.assertEqual((mode, asked, report["event"]), ("learn", 0, event), log)
            self.assertFalse(report["tests_skipped"])

    def test_a_first_push_compares_with_the_commit_before(self):
        git(self.repo, "update-ref", "refs/remotes/origin/main", self.second)
        env = self.gitlab(CI_PIPELINE_SOURCE="push", CI_MERGE_REQUEST_IID="")
        self.assertEqual(self.select(env)[3], self.first)

    def test_forks_make_no_request(self):
        rows = [
            self.gitlab(CI_MERGE_REQUEST_SOURCE_PROJECT_PATH="eve/app"),
            self.gitlab(CI_MERGE_REQUEST_SOURCE_PROJECT_PATH=""),
            self.buildkite(BUILDKITE_PULL_REQUEST_REPO="git://github.com/eve/app.git"),
            self.buildkite(BUILDKITE_PULL_REQUEST_REPO="https://evil.com/acme/app.git"),
            self.buildkite(BUILDKITE_PULL_REQUEST_REPO=""),
            self.buildkite(BUILDKITE_REPO=""),
        ]
        for env in rows:
            mode, sent, asked, _, log = self.select(env)
            self.assertEqual((mode, sent, asked), ("learn", [], 0), log)

    def test_repo_urls(self):
        for url in (
            "git@github.com:acme/app.git",
            "git://github.com/acme/app.git",
            "https://GitHub.com/acme/app",
            "ssh://git@github.com:22/acme/app.git/",
        ):
            self.assertEqual(verify_ci.repo_url(url), ("github.com", "acme/app"), url)
        for url in ("", "app", "/srv/git/app", "https://[::1"):
            self.assertIsNone(verify_ci.repo_url(url), url)

    def test_flags_win_over_variables(self):
        env = self.gitlab(VERIFY_REPO="env/repo", VERIFY_PR="8")
        _, [report], _, _, _ = self.select(env, "--pr", "9", "--private", "false")
        self.assertEqual((report["repo"], report["pr"], report["private"]), ("env/repo", 9, False))
        _, [report], _, _, _ = self.select(env, "--repo", "flag/repo", "--pr", "x")
        self.assertEqual(report["repo"], "flag/repo")
        self.assertNotIn("pr", report)
        mode, [report], _, _, _ = self.select(env, "--event", "Merge Queue")
        self.assertEqual((mode, report["event"]), ("learn", "manual"))

    def missing_base(self, *flags, cwd=None, **env):
        server = self.server((200, b'{"mode":"select"}', {}))
        flags = [*flags, "--server", server.url, "--sample", "0"]
        report = os.path.join(self.tmp, "report.json")
        with open(report, "w") as fh:
            json.dump(LEARN_REPORT, fh)  # of an earlier run
        code, log, scratch = self.script(
            *flags, "--report", report, cwd=cwd, VERIFY_MODE="select", VERIFY_TOKEN=TOKEN, **env
        )
        self.assertEqual(code, 0, log)
        self.assertIn("warning: found no commit to compare with, so this is learn mode", log)
        self.assertEqual(self.ran(scratch), ["verify --learn --base HEAD"], log)
        self.assertEqual(server.requests, [], log)
        self.assertFalse(os.path.exists(report), "a stale report is left")

    def test_a_missing_base_learns_with_a_message(self):
        unknown = "d" * 40
        gone = {"CI_MERGE_REQUEST_TARGET_BRANCH_NAME": "gone"}
        self.missing_base(**self.gitlab(CI_MERGE_REQUEST_DIFF_BASE_SHA=unknown, **gone))
        self.missing_base(**self.buildkite(BUILDKITE_PULL_REQUEST_BASE_BRANCH="gone"))
        # A base that is named is never replaced by another.
        for base in ("nope", "", "--help"):
            self.missing_base("--base=" + base, **self.gitlab())
        # On a pull request, never `HEAD^1`.
        self.missing_base("--event", "pull_request")

    def test_a_shallow_clone_without_the_merge_base_learns(self):
        clone = os.path.join(self.tmp, "clone")
        git(self.tmp, "clone", "-q", "--depth", "1", "file://" + self.repo, clone)
        git(clone, "remote", "set-url", "origin", os.path.join(self.tmp, "gone"))
        self.missing_base("--event", "pull_request", "--base", self.first, cwd=clone)

    def test_a_head_that_is_not_checked_out_learns(self):
        other = git(self.repo, "commit-tree", "HEAD^{tree}", "-p", self.first, "-m", "other")
        for head in (other, "d" * 40, "nope", "--all"):
            flags = ["--event", "pull_request", "--base", self.first, "--head=" + head]
            mode, [report], asked, _, log = self.select({}, *flags, "--repo", "acme/app")
            self.assertEqual((mode, asked, report["commit"]), ("learn", 0, self.second), log)
            self.assertIn("not what is checked out", log)

    def test_flags_only_and_no_network(self):
        report = os.path.join(self.tmp, "out.json")
        flags = ["--event", "pull_request", "--mode", "select", "--sample", "0"]
        flags += ["--base", self.first, "--report", report]
        code, log, scratch = self.script(
            *flags, http_proxy="http://127.0.0.1:9", https_proxy="http://127.0.0.1:9"
        )
        self.assertEqual(code, 0, log)
        self.assertNotIn("warning", log)
        self.assertEqual(self.ran(scratch)[1], "verify --base " + self.first)
        self.assertIn("report: " + report, log)
        with open(report) as fh:
            self.assertEqual(json.load(fh)["head"], self.second)
        self.assertFalse([n for n in os.listdir(scratch) if n.startswith("yonk-verify-")])

    def test_the_exit_status_is_that_of_the_tests(self):
        for mode in ("learn", "select"):
            code, log, scratch = self.script(
                "--mode", mode, "--base", self.first, FAKE_EXIT="3", VERIFY_TOKEN=TOKEN
            )
            self.assertEqual(code, 3, log)
            path = re.search(r"report: (.*)", log).group(1)
            self.assertTrue(os.path.isfile(path) and path.startswith(scratch), log)
            with open(os.path.join(scratch, "log.env")) as fh:
                seen = fh.read()
            self.assertNotIn(TOKEN, seen)
            self.assertNotIn("VERIFY_", seen)
        code, log, _ = self.script("--base", self.first, "--yonk", "/nonexistent")
        self.assertEqual(code, 1)
        self.assertIn("error: could not run", log)

    def test_report_paths(self):
        other = os.path.join(self.tmp, "keep.json")
        with open(other, "w") as fh:
            fh.write("not a report")
        self.script("--base", "nope", "--report", other)
        with open(other) as fh:
            self.assertEqual(fh.read(), "not a report")
        code, log, _ = self.script("--base", self.first, "--report", "/nonexistent/r.json")
        self.assertEqual(code, 0, log)
        self.assertIn("could not write the report", log)


class Guide(unittest.TestCase):
    def setUp(self):
        with open(GUIDE) as fh:
            self.guide = fh.read()
        actions = verify_ci.parser()._actions
        self.flags = [a.option_strings[0] for a in actions if a.dest != "help"]

    def test_each_snippet_uses_real_flags(self):
        blocks = re.findall(r"^```(?:bash|yaml)\n(.*?)^```", self.guide, re.M | re.S)
        used = []
        for block in blocks:
            for line in block.replace("\\\n", " ").splitlines():
                if "verify-action/verify.sh" in line:
                    words = shlex.split(line.strip().removeprefix("- "))
                    start = next(i for i, w in enumerate(words) if w.endswith("/verify.sh"))
                    with self.subTest(line=line):
                        # Exits on a flag or a value that isn't there.
                        args = verify_ci.parser().parse_args(words[start + 1 :])
                        self.assertIn(args.event, (None, "pull_request", "merge_group"))
                        self.assertIn(args.mode, (None, "select"))
                    used.append(line)
        # GitLab, Buildkite, and two on your own machine.
        self.assertEqual(len(used), 4, used)

    def test_flags_variables_and_fields_are_all_there(self):
        self.assertEqual(re.findall(r"^\| `(--[\w-]+)` \|", self.guide, re.M), self.flags)
        names = {"VERIFY_" + f[2:].upper() for f in self.flags} | {"VERIFY_TOKEN"}
        self.assertLessEqual(set(re.findall(r"VERIFY_[A-Z]+", self.guide)), names)
        with open(os.path.join(HERE, "../schemas/files/verify-learn.schema.json")) as fh:
            fields = json.load(fh)["required"]
        ours = ["repo", "pr", "commit", "event", "private", "tests_skipped"]
        table = self.guide.split("## What a report contains")[1]
        self.assertEqual(re.findall(r"^\| `(\w+)` \|", table, re.M), ours + fields)


class Files(unittest.TestCase):
    def setUp(self):
        with open(os.path.join(HERE, "action.yml")) as fh:
            self.action = fh.read()
        with open(os.path.join(HERE, "README.md")) as fh:
            self.readme = fh.read()

    def names(self, section):
        block = re.search(r"^%s:\n((?:  .*\n|\n)+)" % section, self.action, re.M).group(1)
        return re.findall(r"^  ([\w-]+):$", block, re.M)

    def table(self, title):
        block = re.search(r"^#+ %s\n(.*?)(?=^#|\Z)" % title, self.readme, re.M | re.S).group(1)
        return re.findall(r"^\| `([\w-]+)` \|", block, re.M)

    def test_no_expression_reaches_a_shell_script(self):
        lines = self.action.splitlines()
        scripts = 0
        for i, line in enumerate(lines):
            if not line.startswith("      run:"):
                continue
            scripts += 1
            self.assertNotIn("${{", line)
            for body in itertools.takewhile(lambda x: x.startswith("        ") or not x, lines[i + 1 :]):
                self.assertNotIn("${{", body)
        self.assertEqual(scripts, 4)
        # Nor does the action pass on what a pull request's author wrote.
        self.assertNotIn("github.event", self.action)

    def test_the_step_that_runs_the_tests_gets_no_token(self):
        steps = self.action.split("    - name: ")
        having = [s.split("\n")[0] for s in steps if "inputs.token" in s]
        self.assertEqual(having, ["Choose the mode", "Send the report"])

    def test_readme_documents_every_input_output_and_field(self):
        self.assertEqual(self.table("Inputs"), self.names("inputs"))
        self.assertEqual(self.table("Outputs"), self.names("outputs"))
        with open(os.path.join(HERE, "../schemas/files/verify-learn.schema.json")) as fh:
            fields = json.load(fh)["required"]
        ours = ["repo", "pr", "commit", "event", "private", "tests_skipped"]
        self.assertEqual(sorted(self.table("What a report contains")), sorted(fields + ours))

    def test_readme_workflow_uses_real_inputs(self):
        used = re.findall(r"^          ([\w-]+): ", self.readme, re.M)
        self.assertIn("mode", used)
        self.assertLessEqual(set(used) - {"fetch-depth", "node-version"}, set(self.names("inputs")))


if __name__ == "__main__":
    unittest.main()
