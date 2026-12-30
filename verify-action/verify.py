#!/usr/bin/env python3
"""The mode table, test run and upload of Yonk verify, and the steps of its
GitHub Action (verify-action/action.yml).

    verify.py decide   choose learn or select mode
    verify.py run      run `yonk verify` in that mode and write the report
    verify.py upload   send the report to the team's server, if there is one

Everything above "the GitHub Action" below is also what verify.sh runs outside
GitHub (verify_ci.py).

Rules:
- When in doubt, learn: it runs every test, so it only costs time.
- The tests decide the exit status of `run`. Nothing here turns a failure into
  a pass, and `decide` and `upload` never fail the job.
- Only `decide` and `upload` get the token. It is sent in a header, to the
  configured server only, and is never printed.

Standard library only. The Action's inputs come from VERIFY_* variables, and the
values of the pull request from the JSON file at $GITHUB_EVENT_PATH.
"""

import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

MODE_TIMEOUT = 5  # seconds, for the whole request
UPLOAD_TIMEOUT = 15
MAX_ANSWER_BYTES = 64 * 1024
LOCAL_HOSTS = ("localhost", "127.0.0.1", "::1")


# GitHub Actions turns these lines into annotations. verify.sh turns them off.
annotate = True


def say(text):
    print("yonk verify: " + text, flush=True)


def warn(text):
    prefix = "::warning title=yonk verify::" if annotate else "yonk verify: warning: "
    print(prefix + text, flush=True)


def error(text):
    prefix = "::error title=yonk verify::" if annotate else "yonk verify: error: "
    print(prefix + text, flush=True)


def dig(value, *keys):
    """The value at a path of object keys, or None."""
    for key in keys:
        value = value.get(key) if isinstance(value, dict) else None
    return value


def commit_id(value):
    """`value` if it is a full commit hash other than the all-zero one."""
    if isinstance(value, str) and re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", value):
        return value if value.strip("0") else None
    return None


# ------------------------------------------------------------------- server


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """urllib would send the token along to wherever the redirect points."""

    def redirect_request(self, *args, **kwargs):
        return None


def server_url(text):
    """The server's base URL without a trailing slash, or None if invalid."""
    if not re.fullmatch(r"[\x21-\x7e]+", text) or re.search(r"[\\?#]", text):
        return None
    try:
        url = urllib.parse.urlsplit(text)
        host, port = url.hostname, url.port
    except ValueError:
        return None
    if not host or port == 0 or "@" in url.netloc:
        return None
    if url.scheme != "https" and not (url.scheme == "http" and host in LOCAL_HOSTS):
        return None
    return text.rstrip("/")


def connection(server, token):
    """(base URL, token), or None after a warning if one can't be used."""
    token = token.strip()
    url = server_url(server.strip())
    if url is None:
        warn(
            "`server` must be an https URL without a user name, query or fragment "
            "(http only for localhost); not contacting it"
        )
        return None
    if not re.fullmatch(r"[\x21-\x7e]+", token):
        warn("`token` is empty or has invalid characters; not contacting the server")
        return None
    return url, token


def request(url, token, timeout, body=None):
    """GET `url`, or POST `body` as JSON. Returns (body, None) for a 2xx answer,
    else (None, problem). `problem` never has text from the server or the URL.

    In a thread, because urllib's timeout is for each read, not for the whole.
    """
    result = []

    def work():
        try:
            data = None if body is None else json.dumps(body).encode()
            req = urllib.request.Request(url, data=data)
            req.add_header("Accept", "application/json")
            req.add_header("User-Agent", "yonk-verify-action")
            if data is not None:
                req.add_header("Content-Type", "application/json")
            req.add_unredirected_header("Authorization", "Bearer " + token)
            handlers = [NoRedirect]
            if url.startswith("http:"):
                # localhost: a proxy would see the token in clear text.
                handlers.append(urllib.request.ProxyHandler({}))
            opener = urllib.request.build_opener(*handlers)
            with opener.open(req, timeout=timeout) as answer:
                text = answer.read(MAX_ANSWER_BYTES + 1)
                if body is None and answer.status != 200:
                    result.append((None, "HTTP %d" % answer.status))
                elif body is None and len(text) > MAX_ANSWER_BYTES:
                    result.append((None, "the answer is too long"))
                else:
                    result.append((text, None))
        except urllib.error.HTTPError as e:
            result.append((None, "HTTP %d" % e.code))
        except Exception as e:  # its text could have the URL or a proxy password
            result.append((None, type(e).__name__))

    thread = threading.Thread(target=work, daemon=True)
    thread.start()
    thread.join(timeout)
    return result[0] if result else (None, "no answer in %d seconds" % timeout)


def ask_server(repo, server, token):
    """The server's mode for `repo`: `learn` unless it clearly says `select`."""
    target = connection(server, token)
    if target is None:
        return "learn"
    url, token = target
    query = urllib.parse.quote(repo, safe="/")
    text, problem = request(url + "/api/v1/ci/mode?repo=" + query, token, MODE_TIMEOUT)
    if problem is None:
        try:
            mode = dig(json.loads(text), "mode")
        except (ValueError, RecursionError):
            mode = None
        if mode in ("learn", "select"):
            return mode
        problem = "an unknown answer"
    warn("could not get the mode from the server (%s); running every test" % problem)
    return "learn"


# ------------------------------------------------------------------- decide


def in_sample(head_sha, percent):
    """Whether a commit is in the sample that runs every test. The same commit
    always gets the same answer; anything invalid counts as sampled."""
    if not isinstance(head_sha, str) or not head_sha:
        return True
    if not re.fullmatch(r"[0-9]{1,3}", percent) or int(percent) > 100:
        return True
    digest = hashlib.sha256(head_sha.encode("utf-8", "replace")).hexdigest()
    return int(digest[:8], 16) % 100 < int(percent)


def decide(event_name, input_mode, sampled, answer):
    """The mode to run. `answer` is the server's, None without a server."""
    if (
        event_name == "pull_request"
        and input_mode == "select"
        and not sampled
        and answer in (None, "select")
    ):
        return "select"
    return "learn"


def choose_mode(event_name, input_mode, percent, sha, server, token, repo, fork, doubt=None):
    """The mode to run, asking the server if its answer matters. `sha` is the
    pull request's head commit, and `doubt` says why nothing may be skipped."""
    has_server = bool(server.strip())
    sampled, answer = False, None
    if input_mode not in ("learn", "select"):
        warn("`mode` must be `learn` or `select`; running every test")
        why = "`mode` is invalid"
    elif input_mode == "learn":
        why = "`mode` is learn"
    elif event_name != "pull_request":
        why = "only pull requests can skip tests"
    elif doubt:
        answer, why = "learn", doubt
    else:
        if not re.fullmatch(r"[0-9]{1,3}", percent) or int(percent) > 100:
            warn("`sample` must be a whole number from 0 to 100; running every test")
        sampled = in_sample(sha, percent)
        if sampled:
            why = "this commit is in the sample that runs every test"
        elif not has_server:
            why = "`mode` is select"
        elif fork:
            answer = "learn"
            why = "a pull request from a fork can't ask the server"
        else:
            answer = ask_server(repo, server, token)
            why = "the server's mode is " + answer
            if answer == "learn":
                why += ", or it is unknown"
    mode = decide(event_name, input_mode, sampled, answer)
    say("%s mode (%s)" % (mode, why))
    return mode


# ---------------------------------------------------------------------- run


def git(*args):
    """Git's output without the final newline, or None if it fails."""
    p = subprocess.run(["git", *args], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    return p.stdout.decode(errors="replace").strip() if p.returncode == 0 else None


def base_candidates(event_name, commits, branch):
    """What to compare with, best first: the commits the CI names, then the
    target (or default) branch. Never `HEAD^1` on a pull request: with the
    branch checked out instead of a merge commit, it would see the last commit
    only."""
    candidates = [commit_id(c) for c in commits]
    candidates.append(branch and "refs/remotes/origin/%s" % branch)
    if event_name != "pull_request":
        candidates.append("HEAD^1")
    return [c for c in candidates if c]


def find_base(candidates):
    """The first candidate's merge base with HEAD that isn't HEAD itself, as an
    empty diff would select nothing. None if there is none.

    Always explicit: on a push to main, `yonk verify` would compare main with
    itself.
    """
    if git("rev-parse", "--is-shallow-repository") == "true":
        if git("fetch", "--quiet", "--no-tags", "--unshallow", "origin") is None:
            warn("could not fetch the full history; check out all of it")
    head = git("rev-parse", "HEAD")
    for rev in candidates:
        if rev.startswith("-"):
            continue
        found = git("rev-parse", "--verify", "--quiet", rev + "^{commit}")
        if found is None and commit_id(rev):
            git("fetch", "--quiet", "--no-tags", "origin", rev)
            found = git("rev-parse", "--verify", "--quiet", rev + "^{commit}")
        base = found and git("merge-base", found, "HEAD")
        if base and base != head:
            return base
    return None


def read_plan(yonk, base, env):
    """What `yonk verify` would run, or None if it can't tell."""
    p = subprocess.run([yonk, "verify", "--base", base, "--json"], stdout=subprocess.PIPE, env=env)
    if p.returncode != 0:
        return None
    try:
        plan = json.loads(p.stdout)
    except (ValueError, RecursionError):
        return None

    def count(key):
        return type(dig(plan, key)) is int and plan[key] >= 0

    ok = (
        dig(plan, "mode") in ("selected", "full", "none")
        and isinstance(dig(plan, "base"), str)
        and isinstance(dig(plan, "reason"), (str, type(None)))
        and count("selected")
        and count("total_tests")
    )
    return plan if ok else None


def select_report(plan, plan_seconds, run_seconds):
    """A report with the fields of `yonk verify --learn --report`. What was
    skipped didn't run, so its time and failures are unknown, not measured."""
    plan_seconds = round(plan_seconds, 3)
    return {
        "schema": "yonk/verify-learn",
        "schema_version": 1,
        "base": plan["base"],
        "head": git("rev-parse", "HEAD") or "",
        "mode": plan["mode"],
        "reason": plan.get("reason"),
        "selected": plan["selected"],
        "total_tests": plan["total_tests"],
        # `yonk verify` makes the same plan again before it runs the tests.
        "selected_seconds": round(max(0.0, run_seconds - plan_seconds), 3),
        "skipped_seconds": 0.0,
        "unattributed_seconds": 0.0,
        "rerun_seconds": 0.0,
        "yonk_seconds": plan_seconds,
        "saved_seconds": 0.0,
        "slower_seconds": plan_seconds,
        "missed": [],
        "flaky": [],
    }


def run_tests(yonk, mode, base, report, env):
    """Run the tests and write `report`. Returns (exit status, the mode that
    ran, whether tests were left out). Without a base, every test runs and
    there is no report, as there is nothing to compare with."""
    child_env = {k: v for k, v in env.items() if not k.startswith("VERIFY_")}
    if base is None:
        warn(
            "found no commit to compare with, so this is learn mode: every test runs, "
            "there is no report, and what the output below says about the selection "
            "means nothing. Check out the full history, or name the base"
        )
        child_env.pop("GITHUB_STEP_SUMMARY", None)
        cmd = [yonk, "verify", "--learn", "--base", "HEAD"]
        return exit_status(subprocess.run(cmd, env=child_env).returncode), "learn", False
    skipped = False
    plan = None
    if mode == "select":
        start = time.monotonic()
        plan = read_plan(yonk, base, child_env)
        plan_seconds = time.monotonic() - start
        if plan is None:
            warn("`yonk verify --json` gave no usable plan; running every test")
            mode = "learn"
    if plan is None:
        cmd = [yonk, "verify", "--learn", "--base", base, "--report", report]
        code = subprocess.run(cmd, env=child_env).returncode
    else:
        skipped = plan["mode"] != "full" and plan["selected"] < plan["total_tests"]
        start = time.monotonic()
        code = subprocess.run([yonk, "verify", "--base", base], env=child_env).returncode
        run_seconds = time.monotonic() - start
        with open(report, "w", encoding="utf-8") as fh:
            json.dump(select_report(plan, plan_seconds, run_seconds), fh, indent=2)
    if not os.path.isfile(report):
        warn("`yonk verify` wrote no report")
    return exit_status(code), mode, skipped


def exit_status(code):
    """A killed process (a negative code) is a failure too."""
    return code if 0 <= code <= 255 else 1


# ------------------------------------------------------------------- upload


def send_report(server, token, path, ours):
    """Send the report at `path` with the keys in `ours`. Never fails."""
    target = connection(server, token)
    if target is None:
        return
    try:
        with open(path, encoding="utf-8") as fh:
            body = json.load(fh)
    except (OSError, ValueError):
        body = None
    if not isinstance(body, dict):
        warn("could not read the report; not sending it")
        return
    body.update(ours)
    url, token = target
    _, problem = request(url + "/api/v1/ci/reports", token, UPLOAD_TIMEOUT, body)
    if problem is None:
        say("sent the report to the server")
    else:
        warn("could not send the report to the server (%s)" % problem)


# -------------------------------------------------------- the GitHub Action


def set_outputs(values):
    path = os.environ.get("GITHUB_OUTPUT")
    if path:
        with open(path, "a", encoding="utf-8") as fh:
            for name, value in values.items():
                fh.write("%s=%s\n" % (name, value))


def load_event():
    try:
        with open(os.environ.get("GITHUB_EVENT_PATH", ""), encoding="utf-8") as fh:
            event = json.load(fh)
    except (OSError, ValueError):
        return {}
    return event if isinstance(event, dict) else {}


def is_fork(event_name, event):
    """Whether this is a pull request from another repository (or a deleted
    one), which gets no secrets."""
    if not event_name.startswith("pull_request") and "pull_request" not in event:
        return False
    head = dig(event, "pull_request", "head", "repo", "full_name")
    return head is None or head != dig(event, "repository", "full_name")


def mask_token():
    """Hide the token in the log, whatever prints it later."""
    for line in os.environ.get("VERIFY_TOKEN", "").splitlines():
        if line.strip():
            print("::add-mask::" + line.strip().replace("%", "%25"), flush=True)


def step_decide():
    env = os.environ
    event_name, event = env.get("GITHUB_EVENT_NAME", ""), load_event()
    mode = choose_mode(
        event_name,
        env.get("VERIFY_MODE", "").strip(),
        env.get("VERIFY_SAMPLE", "").strip(),
        dig(event, "pull_request", "head", "sha"),
        env.get("VERIFY_SERVER", ""),
        env.get("VERIFY_TOKEN", ""),
        env.get("GITHUB_REPOSITORY", ""),
        is_fork(event_name, event),
    )
    set_outputs({"mode": mode})
    return 0


def github_base_candidates(event_name, event):
    if event_name == "pull_request":
        commit = dig(event, "pull_request", "base", "sha")
        branch = dig(event, "pull_request", "base", "ref")
    elif event_name == "merge_group":
        commit, branch = dig(event, "merge_group", "base_sha"), None
    else:
        commit, branch = event.get("before"), dig(event, "repository", "default_branch")
    return base_candidates(event_name, [commit], branch)


def step_run():
    env = os.environ
    mode = "select" if env.get("VERIFY_MODE") == "select" else "learn"
    event_name = env.get("GITHUB_EVENT_NAME", "")
    base = find_base(github_base_candidates(event_name, load_event()))
    # Outside the repository, where it would count as a change.
    folder = tempfile.mkdtemp(prefix="yonk-verify-", dir=env.get("RUNNER_TEMP") or None)
    report = os.path.join(folder, "report.json")
    code, mode, skipped = run_tests(env.get("VERIFY_YONK", ""), mode, base, report, env)
    outputs = {"mode": mode, "tests-skipped": "true" if skipped else "false"}
    if os.path.isfile(report):
        outputs["report"] = report
    set_outputs(outputs)
    return code


def step_upload():
    env = os.environ
    event_name, event = env.get("GITHUB_EVENT_NAME", ""), load_event()
    if not env.get("VERIFY_SERVER", "").strip() or is_fork(event_name, event):
        return 0
    head_sha = commit_id(dig(event, "pull_request", "head", "sha"))
    ours = {
        "repo": env.get("GITHUB_REPOSITORY", ""),
        "commit": head_sha or env.get("GITHUB_SHA", ""),
        "event": event_name,
        "tests_skipped": env.get("VERIFY_TESTS_SKIPPED") == "true",
    }
    number = dig(event, "pull_request", "number")
    if type(number) is int:
        ours["pr"] = number
    private = dig(event, "repository", "private")
    if isinstance(private, bool):  # never guessed
        ours["private"] = private
    send_report(env.get("VERIFY_SERVER", ""), env.get("VERIFY_TOKEN", ""), env.get("VERIFY_REPORT", ""), ours)
    return 0


def main(args):
    if args == ["run"]:
        try:
            return step_run()
        except OSError as e:
            error("could not run `yonk verify` (%s)" % type(e).__name__)
            return 1
    if args not in (["decide"], ["upload"]):
        print("usage: verify.py decide|run|upload", file=sys.stderr)
        return 2
    try:
        mask_token()
        return step_decide() if args == ["decide"] else step_upload()
    except Exception as e:  # no mode output means learn
        warn("`%s` failed (%s)" % (args[0], type(e).__name__))
        return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
