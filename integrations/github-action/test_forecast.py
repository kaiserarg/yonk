"""Tests for forecast.py (the Yonk check Action's conflict forecast).

Run by `cargo test` (crates/yonk/tests/github_action_forecast.rs), which sets
YONK_BIN to the freshly built `yonk`. The end-to-end tests build fixture
repositories with conflicted pull requests and talk to a fake GitHub API on
127.0.0.1; nothing leaves the machine.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import forecast  # noqa: E402

YONK = os.environ.get("YONK_BIN", "")

# Never talk to the real GitHub from a test: only the fake API on 127.0.0.1
# gets a token (ActionEndToEnd sets it), so nothing is ever posted.
for _k in ("GITHUB_TOKEN", "GITHUB_API_URL", "GITHUB_REPOSITORY", "PR_NUMBER"):
    os.environ.pop(_k, None)


# ------------------------------------------------------------- fixture repo


class Repo:
    def __init__(self):
        self.dir = tempfile.mkdtemp(prefix="yonk-forecast-test-")
        self.git("init", "-q", "-b", "main")

    def git(self, *args):
        env = dict(
            os.environ,
            GIT_AUTHOR_NAME="t",
            GIT_AUTHOR_EMAIL="t@t",
            GIT_COMMITTER_NAME="t",
            GIT_COMMITTER_EMAIL="t@t",
            GIT_CONFIG_GLOBAL=os.devnull,
            GIT_CONFIG_NOSYSTEM="1",
        )
        return subprocess.run(
            ["git", "-C", self.dir, *args], check=True, env=env, capture_output=True
        ).stdout.decode()

    def commit(self, files, msg):
        for path, text in files.items():
            full = os.path.join(self.dir, path)
            if text is None:
                self.git("rm", "-q", path)
                continue
            with open(full, "w") as fh:
                fh.write(text)
            self.git("add", path)
        self.git("commit", "-q", "-m", msg)

    def close(self):
        shutil.rmtree(self.dir, ignore_errors=True)


PY_BASE = "def a():\n    return 1\n"
PY_MAIN = PY_BASE + "\n\ndef b():\n    return 2\n"
PY_PR = PY_BASE + "\n\ndef c():\n    return 3\n"


def conflicted_pr(extra_base=None, extra_main=None, extra_pr=None):
    """A repo whose `pr` branch conflicts with `main` in Git.

    m.py: both sides append a different function at the end of the file
    (Git conflicts, Yonk merges). The extra_* dicts add more files.
    """
    r = Repo()
    r.commit(dict({"m.py": PY_BASE}, **(extra_base or {})), "base")
    r.git("checkout", "-q", "-b", "pr")
    r.commit(dict({"m.py": PY_PR}, **(extra_pr or {})), "pr")
    r.git("checkout", "-q", "main")
    r.commit(dict({"m.py": PY_MAIN}, **(extra_main or {})), "main")
    return r


# --------------------------------------------------------------- fake GitHub


class FakeGitHub:
    """Issue-comments endpoints of the GitHub REST API, in memory."""

    def __init__(self, page_size=100, fail_writes=None):
        self.comments = []  # {"id", "body"}
        self.requests = []  # (method, path, auth header)
        self.page_size = page_size
        self.fail_writes = fail_writes
        self.next_id = 1000
        fake = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def _send(self, code, obj, link=None):
                data = json.dumps(obj).encode()
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                if link:
                    self.send_header("Link", link)
                self.end_headers()
                self.wfile.write(data)

            def _body(self):
                n = int(self.headers.get("Content-Length", 0))
                return json.loads(self.rfile.read(n))

            def do_GET(self):
                fake.requests.append(("GET", self.path, self.headers.get("Authorization")))
                path, _, query = self.path.partition("?")
                page = 1
                for kv in query.split("&"):
                    if kv.startswith("page="):
                        page = int(kv[5:])
                ps = fake.page_size
                chunk = fake.comments[(page - 1) * ps : page * ps]
                link = None
                if page * ps < len(fake.comments):
                    link = '<http://127.0.0.1:%d%s?per_page=100&page=%d>; rel="next"' % (
                        fake.port,
                        path,
                        page + 1,
                    )
                self._send(200, chunk, link)

            def do_POST(self):
                fake.requests.append(("POST", self.path, self.headers.get("Authorization")))
                if fake.fail_writes:
                    return self._send(fake.fail_writes, {"message": "nope"})
                c = {"id": fake.next_id, "body": self._body()["body"]}
                fake.next_id += 1
                fake.comments.append(c)
                self._send(201, c)

            def do_PATCH(self):
                fake.requests.append(("PATCH", self.path, self.headers.get("Authorization")))
                if fake.fail_writes:
                    return self._send(fake.fail_writes, {"message": "nope"})
                cid = int(self.path.rsplit("/", 1)[1])
                for c in fake.comments:
                    if c["id"] == cid:
                        c["body"] = self._body()["body"]
                        return self._send(200, c)
                self._send(404, {"message": "not found"})

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    @property
    def url(self):
        return "http://127.0.0.1:%d" % self.port

    def close(self):
        self.server.shutdown()
        self.server.server_close()

    def forecast_comments(self):
        return [c for c in self.comments if forecast.MARKER in c["body"]]


# ------------------------------------------------------------------- units


class UnitTests(unittest.TestCase):
    def test_parse_merge_tree(self):
        out = (
            b"tree\0"
            b"100644 aaa 1\tf.py\x00100644 bbb 2\tf.py\x00100644 ccc 3\tf.py\0"
            b"100644 ddd 1\tg\x00100644 eee 3\tg\0"
            b"\0"
        )
        got = forecast.parse_merge_tree(out)
        self.assertEqual(sorted(got), ["f.py", "g"])
        self.assertEqual(got["f.py"][2], ("100644", "bbb"))
        self.assertNotIn(2, got["g"])

    def test_parse_merge_tree_rejects_garbage(self):
        with self.assertRaises(ValueError):
            forecast.parse_merge_tree(b"tree\0junk\0")

    def test_plan(self):
        cases = [
            # (conflicted, resolved, unresolved, existing) -> action
            ((True, ["a"], [], None), ("create", None)),
            ((True, ["a"], ["b"], None), ("create", None)),
            ((True, [], ["b"], None), ("skip", None)),
            ((False, [], [], None), ("skip", None)),
            ((True, [], ["b"], 7), ("update", 7)),
            ((False, [], [], 7), ("update", 7)),
            ((True, ["a"], [], 7), ("update", 7)),
        ]
        for (conflicted, res, unres, existing), want in cases:
            r = {"conflicted": conflicted, "resolved": res, "unresolved": unres}
            self.assertEqual(forecast.plan(r, existing), want, (r, existing))

    def test_render_headlines(self):
        cases = [
            ({"conflicted": True, "resolved": ["a.py"], "unresolved": []},
             "Yonk would merge this conflict cleanly"),
            ({"conflicted": True, "resolved": ["a.py"], "unresolved": ["b.py"]},
             "Yonk would resolve 1 of the 2 conflicted files"),
            ({"conflicted": True, "resolved": [], "unresolved": ["b.py"]},
             "Yonk would not resolve this conflict either"),
            ({"conflicted": False, "resolved": [], "unresolved": []},
             "No merge conflict"),
        ]
        for result, headline in cases:
            body = forecast.render(result, "`main`")
            self.assertTrue(body.startswith(forecast.MARKER), body)
            self.assertIn(headline, body)
            self.assertIn(forecast.INSTALL, body)
            self.assertIn("`npm install -g yonk-cli && yonk setup`", body)
            self.assertNotIn("npx", body)
            if result["unresolved"]:
                self.assertNotIn("merge this conflict cleanly", body)

    def test_render_caps_long_lists(self):
        r = {"conflicted": True, "resolved": ["f%d" % i for i in range(30)], "unresolved": []}
        body = forecast.render(r)
        self.assertIn("and 10 more", body)
        self.assertNotIn("`f25`", body)

    def test_next_link(self):
        link = '<https://x/a?page=2>; rel="next", <https://x/a?page=5>; rel="last"'
        self.assertEqual(forecast._next_link(link), "https://x/a?page=2")
        self.assertIsNone(forecast._next_link('<https://x/a?page=1>; rel="prev"'))
        self.assertIsNone(forecast._next_link(""))

    def test_find_existing(self):
        comments = [{"id": 1, "body": "hi"}, {"id": 2, "body": None},
                    {"id": 3, "body": forecast.MARKER + " x"}]
        self.assertEqual(forecast.find_existing(comments), 3)
        self.assertIsNone(forecast.find_existing(comments[:2]))


# ---------------------------------------------------- end to end (fixtures)


@unittest.skipUnless(YONK, "set YONK_BIN to a yonk binary (cargo test does)")
class ForecastFixtures(unittest.TestCase):
    def run_forecast(self, repo):
        return forecast.forecast(repo.dir, YONK, "main", "pr")

    def test_yonk_resolves_false_conflict(self):
        r = conflicted_pr()
        try:
            got = self.run_forecast(r)
            self.assertEqual(got, {"conflicted": True, "resolved": ["m.py"], "unresolved": []})
        finally:
            r.close()

    def test_real_conflict_is_not_claimed(self):
        r = conflicted_pr(
            extra_base={"c.py": "def f():\n    return 1\n"},
            extra_main={"c.py": "def f():\n    return 2\n"},
            extra_pr={"c.py": "def f():\n    return 3\n"},
        )
        try:
            got = self.run_forecast(r)
            self.assertEqual(got["resolved"], ["m.py"])
            self.assertEqual(got["unresolved"], ["c.py"])
        finally:
            r.close()

    def test_modify_delete_is_unresolved(self):
        r = conflicted_pr(
            extra_base={"d.txt": "x\n"},
            extra_main={"d.txt": None},
            extra_pr={"d.txt": "y\n"},
        )
        try:
            got = self.run_forecast(r)
            self.assertEqual(got["unresolved"], ["d.txt"])
        finally:
            r.close()

    def test_binary_conflict_is_unresolved(self):
        r = conflicted_pr(
            extra_base={"b.bin": "a\0b\n"},
            extra_main={"b.bin": "a\0c\n"},
            extra_pr={"b.bin": "a\0d\n"},
        )
        try:
            got = self.run_forecast(r)
            self.assertIn("b.bin", got["unresolved"])
            self.assertNotIn("b.bin", got["resolved"])
        finally:
            r.close()

    def test_no_conflict(self):
        r = Repo()
        try:
            r.commit({"m.py": PY_BASE}, "base")
            r.git("checkout", "-q", "-b", "pr")
            r.commit({"n.py": "x = 1\n"}, "pr")
            r.git("checkout", "-q", "main")
            got = self.run_forecast(r)
            self.assertEqual(got, {"conflicted": False, "resolved": [], "unresolved": []})
        finally:
            r.close()

    def test_bad_yonk_binary_never_claims_clean(self):
        r = conflicted_pr()
        try:
            got = forecast.forecast(r.dir, "/nonexistent/yonk", "main", "pr")
            self.assertEqual(got["resolved"], [])
            self.assertEqual(got["unresolved"], ["m.py"])
        finally:
            r.close()


@unittest.skipUnless(YONK, "set YONK_BIN to a yonk binary (cargo test does)")
class ActionEndToEnd(unittest.TestCase):
    """main() as the Action step runs it, against a fake GitHub API."""

    def setUp(self):
        self.repo = conflicted_pr()
        self.api = FakeGitHub(page_size=2)
        self.env = {
            "GITHUB_TOKEN": "t0ken",
            "GITHUB_REPOSITORY": "acme/app",
            "GITHUB_API_URL": self.api.url,
            # The fake API is local: never route it through a proxy.
            "NO_PROXY": "127.0.0.1,localhost",
            "no_proxy": "127.0.0.1,localhost",
        }
        self.saved = {k: os.environ.get(k) for k in self.env}
        os.environ.update(self.env)

    def tearDown(self):
        for k, v in self.saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        self.api.close()
        self.repo.close()

    def main(self, *extra):
        args = ["--yonk", YONK, "--base", "main", "--head", "pr", "--repo", self.repo.dir,
                "--pr", "42", "--base-label", "main", *extra]
        return forecast.main(args)

    def test_posts_once_then_updates_in_place(self):
        # Unrelated comments push the forecast onto a later page.
        self.api.comments += [{"id": i, "body": "lgtm"} for i in range(1, 4)]
        self.assertEqual(self.main(), 0)
        mine = self.api.forecast_comments()
        self.assertEqual(len(mine), 1)
        self.assertIn("Yonk would merge this conflict cleanly", mine[0]["body"])
        self.assertIn("`m.py`", mine[0]["body"])
        self.assertIn(forecast.INSTALL, mine[0]["body"])
        self.assertTrue(all(a == "Bearer t0ken" for _, _, a in self.api.requests))
        self.assertTrue(all(p.startswith("/repos/acme/app/issues/") for _, p, _ in self.api.requests))

        # A second push: same comment, updated in place, no new comment.
        self.repo.git("checkout", "-q", "pr")
        self.repo.commit({"c.py": "def f():\n    return 3\n"}, "more")
        self.repo.git("checkout", "-q", "main")
        self.repo.commit({"c.py": "def f():\n    return 2\n"}, "more")
        self.assertEqual(self.main(), 0)
        mine2 = self.api.forecast_comments()
        self.assertEqual(len(mine2), 1)
        self.assertEqual(mine2[0]["id"], mine[0]["id"])
        self.assertIn("Yonk would resolve 1 of the 2 conflicted files", mine2[0]["body"])
        self.assertEqual([m for m, _, _ in self.api.requests].count("POST"), 1)
        self.assertEqual([m for m, _, _ in self.api.requests].count("PATCH"), 1)

    def test_conflict_gone_updates_existing_comment(self):
        self.assertEqual(self.main(), 0)
        # Resolve: PR now matches main exactly.
        self.repo.git("checkout", "-q", "pr")
        self.repo.git("merge", "-q", "-X", "theirs", "main")
        self.repo.git("checkout", "-q", "main")
        self.assertEqual(self.main(), 0)
        mine = self.api.forecast_comments()
        self.assertEqual(len(mine), 1)
        self.assertIn("No merge conflict", mine[0]["body"])

    def test_no_comment_when_yonk_cannot_help(self):
        r = Repo()
        try:
            r.commit({"c.py": "def f():\n    return 1\n"}, "base")
            r.git("checkout", "-q", "-b", "pr")
            r.commit({"c.py": "def f():\n    return 3\n"}, "pr")
            r.git("checkout", "-q", "main")
            r.commit({"c.py": "def f():\n    return 2\n"}, "main")
            args = ["--yonk", YONK, "--base", "main", "--head", "pr", "--repo", r.dir, "--pr", "42"]
            self.assertEqual(forecast.main(args), 0)
            self.assertEqual(self.api.comments, [])
            self.assertNotIn("POST", [m for m, _, _ in self.api.requests])
        finally:
            r.close()

    def test_read_only_token_warns_and_succeeds(self):
        self.api.fail_writes = 403
        self.assertEqual(self.main(), 0)
        self.assertEqual(self.api.comments, [])

    def test_opt_out_makes_no_calls(self):
        self.assertEqual(self.main("--no-comment"), 0)
        self.assertEqual(self.api.requests, [])
        self.assertEqual(self.api.comments, [])

    def test_opt_out_leaves_an_existing_comment_alone(self):
        self.assertEqual(self.main(), 0)
        before = [dict(c) for c in self.api.comments]
        n = len(self.api.requests)
        self.assertEqual(self.main("--no-comment"), 0)
        self.assertEqual(self.api.comments, before)
        self.assertEqual(len(self.api.requests), n)

    def test_not_a_pull_request_makes_no_calls(self):
        self.assertEqual(self.main("--pr", ""), 0)
        self.assertEqual(self.api.requests, [])

    def test_bad_revision_never_fails_the_job(self):
        args = ["--yonk", YONK, "--base", "nope", "--head", "pr", "--repo", self.repo.dir,
                "--pr", "42"]
        self.assertEqual(forecast.main(args), 0)
        self.assertEqual(self.api.requests, [])


def composite_step(path, name):
    """The `env` mapping and `run` script of step `name` in a composite
    action.yml, read line by line (PyYAML is not always installed)."""
    with open(path) as fh:
        lines = fh.read().split("\n")
    start = next(i for i, l in enumerate(lines) if l.strip() == "- name: %s" % name)
    indent = len(lines[start]) - len(lines[start].lstrip()) + 2
    step = {"env": {}, "run": None, "if": None}
    i = start + 1
    while i < len(lines):
        line = lines[i]
        if line.strip() and len(line) - len(line.lstrip()) < indent:
            break  # the next step or section
        key = line.strip()
        if key.startswith("if: "):
            step["if"] = key[4:]
        elif key == "env:":
            i += 1
            while i < len(lines) and len(lines[i]) - len(lines[i].lstrip()) > indent:
                k, _, v = lines[i].strip().partition(": ")
                step["env"][k] = v
                i += 1
            continue
        elif key == "run: |":
            body = []
            i += 1
            while i < len(lines) and (
                not lines[i].strip() or len(lines[i]) - len(lines[i].lstrip()) > indent
            ):
                body.append(lines[i][indent + 2 :])
                i += 1
            step["run"] = "\n".join(body).strip() + "\n"
            continue
        i += 1
    return step


CHECK_ACTION = os.path.join(
    os.path.dirname(os.path.abspath(__file__)), "..", "..", "action", "action.yml"
)


@unittest.skipUnless(YONK, "set YONK_BIN to a yonk binary (cargo test does)")
class CheckActionForecastStep(unittest.TestCase):
    """The yonk check Action (action/action.yml) runs forecast.py: its
    "Conflict forecast" step, run as GitHub would, with every `${{ }}`
    expression filled in, against a conflicted PR and a fake GitHub API."""

    def setUp(self):
        self.step = composite_step(CHECK_ACTION, "Conflict forecast")
        self.repo = conflicted_pr()
        self.api = FakeGitHub()

    def tearDown(self):
        self.api.close()
        self.repo.close()

    def run_step(self, conflict_comment="true", base="main", pr="42"):
        values = {
            "steps.install.outputs.bin": YONK,
            "inputs.base": base,
            "inputs.head": "pr",
            "inputs.conflict-comment": conflict_comment,
            "inputs.github-token": "t0ken",
            "github.event.pull_request.base.ref": "main",
            "github.event.pull_request.number": pr,
            "github.action_path": os.path.dirname(os.path.abspath(CHECK_ACTION)),
        }

        def fill(text):
            out = text
            while "${{" in out:
                a = out.index("${{")
                b = out.index("}}", a)
                expr = out[a + 3 : b].strip()
                self.assertIn(expr, values, "unexpected expression in the step env")
                out = out[:a] + values[expr] + out[b + 2 :]
            return out

        env = {k: fill(v) for k, v in self.step["env"].items()}
        env.update(
            GITHUB_REPOSITORY="acme/app",
            GITHUB_API_URL=self.api.url,
            NO_PROXY="127.0.0.1,localhost",
            no_proxy="127.0.0.1,localhost",
            PATH=os.environ.get("PATH", ""),
            HOME=os.environ.get("HOME", self.repo.dir),
            GIT_CONFIG_GLOBAL=os.devnull,
            GIT_CONFIG_NOSYSTEM="1",
        )
        # GitHub runs `shell: bash` steps as `bash -e {0}`.
        return subprocess.run(
            ["bash", "-e", "-c", self.step["run"]],
            cwd=self.repo.dir,
            env=env,
            capture_output=True,
            text=True,
        )

    def test_step_wiring(self):
        env = self.step["env"]
        self.assertEqual(env["CONFLICT_COMMENT"], "${{ inputs.conflict-comment }}")
        self.assertEqual(env["GITHUB_TOKEN"], "${{ inputs.github-token }}")
        self.assertTrue(env["FORECAST_PY"].endswith("/integrations/github-action/forecast.py"))
        action_dir = os.path.dirname(os.path.abspath(CHECK_ACTION))
        script = env["FORECAST_PY"].replace("${{ github.action_path }}", action_dir)
        self.assertTrue(os.path.isfile(script), script)
        # Runs after a strict failure of the check, never without a binary.
        self.assertIn("always()", self.step["if"])
        self.assertIn("steps.install.outputs.bin", self.step["if"])

    def test_check_action_comments_on_a_conflicted_pr(self):
        p = self.run_step()
        self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertIn("1 of 1 conflicted file(s) resolved by Yonk", p.stdout)
        mine = self.api.forecast_comments()
        self.assertEqual(len(mine), 1)
        self.assertIn("Yonk would merge this conflict cleanly", mine[0]["body"])
        self.assertIn("`main`", mine[0]["body"])
        self.assertTrue(all(a == "Bearer t0ken" for _, _, a in self.api.requests))
        # A rerun updates the same comment.
        self.assertEqual(self.run_step().returncode, 0)
        self.assertEqual(len(self.api.forecast_comments()), 1)
        self.assertEqual([m for m, _, _ in self.api.requests].count("POST"), 1)

    def test_conflict_comment_false_opts_out(self):
        p = self.run_step(conflict_comment="false")
        self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertIn("conflict-comment is off", p.stdout)
        self.assertEqual(self.api.requests, [])

    def test_never_fails_the_job(self):
        for base, pr in (("nope", "42"), ("", "42"), ("main", "")):
            p = self.run_step(base=base, pr=pr)
            self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertEqual(self.api.comments, [])


class ActionManifest(unittest.TestCase):
    """action.yml wires forecast.py in with the opt-out input."""

    def setUp(self):
        here = os.path.dirname(os.path.abspath(__file__))
        with open(os.path.join(here, "action.yml")) as fh:
            self.text = fh.read()

    def test_manifest(self):
        try:
            import yaml
        except ImportError:
            self.skipTest("PyYAML not installed")
        doc = yaml.safe_load(self.text)
        self.assertEqual(doc["runs"]["using"], "composite")
        self.assertEqual(doc["inputs"]["conflict-comment"]["default"], "true")
        steps = {s["name"]: s for s in doc["runs"]["steps"]}
        step = steps["Conflict forecast"]
        self.assertIn("forecast.py", step["env"]["FORECAST_PY"])
        self.assertEqual(step["env"]["CONFLICT_COMMENT"], "${{ inputs.conflict-comment }}")
        self.assertIn("--no-comment", step["run"])
        # Advice only: the step never fails the job.
        self.assertIn("|| echo", step["run"])
        self.assertTrue(os.path.isfile(
            os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../install.sh")))


if __name__ == "__main__":
    unittest.main()
