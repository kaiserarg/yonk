"""Yonk verify outside the GitHub Action: what verify.sh runs.

The values of the run come from flags, then VERIFY_* variables, then the
variables of GitLab CI or Buildkite. The mode table, the test run and the
upload are those of verify.py, so the rules are the same everywhere.

The token is read from VERIFY_TOKEN only: a flag would show in the process
list. It is never printed, and the tests don't get it.
"""

import argparse
import json
import os
import re
import shutil
import sys
import tempfile
import urllib.parse

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import verify  # noqa: E402

GITLAB_MERGE_REQUESTS = {
    "detached": "pull_request",
    "merged_result": "pull_request",
    "merge_train": "merge_group",  # the merge queue
}


def parser():
    p = argparse.ArgumentParser(
        prog="verify.sh",
        allow_abbrev=False,
        description="Run `yonk verify` in learn or select mode, in the repository of "
        "the current directory. Each flag can also be set as VERIFY_<NAME>.",
    )
    for name, what in (
        ("mode", "`learn` (default) runs every test; `select` can skip some on a pull request"),
        ("sample", "percentage of pull request commits that still run every test (default 5)"),
        ("event", "pull_request, merge_group (the merge queue), push or manual (default)"),
        ("base", "the commit or ref to compare with"),
        ("head", "the pull request's head commit, which must be checked out (default HEAD)"),
        ("repo", "the repository, `owner/name`"),
        ("pr", "the pull request's number"),
        ("private", "`true` or `false`, for the report"),
        ("server", "send the report to this server (https); its token is VERIFY_TOKEN"),
        ("report", "where to write the report (default: a new temporary file)"),
        ("yonk", "the yonk binary (default: `yonk` in PATH)"),
    ):
        p.add_argument("--" + name, help=what)
    return p


def repo_url(url):
    """(host, path) of a git URL such as `git@host:owner/name.git`, or None."""
    scp = re.fullmatch(r"(?:[^@/]+@)?([^:/]+):(?!//)(.+)", url)
    try:
        if scp:
            host, path = scp.groups()
        else:
            parts = urllib.parse.urlsplit(url)
            host, path = parts.hostname, parts.path
    except ValueError:
        return None
    path = path.strip("/")
    if path.endswith(".git"):
        path = path[:-4]
    return (host.lower(), path) if host and path else None


def gitlab(env):
    """The run as GitLab CI describes it."""
    get = env.get
    number = get("CI_MERGE_REQUEST_IID")
    project = get("CI_MERGE_REQUEST_PROJECT_PATH")
    found = {
        "repo": project or get("CI_PROJECT_PATH"),
        "pr": number,
        "private": {"private": "true", "internal": "true", "public": "false"}.get(
            get("CI_PROJECT_VISIBILITY")
        ),
        "branch": get("CI_DEFAULT_BRANCH"),
        "commits": [],
        "fork": False,
    }
    if number:
        found["event"] = GITLAB_MERGE_REQUESTS.get(get("CI_MERGE_REQUEST_EVENT_TYPE"), "manual")
        # The first is the target branch's head, set for merged results.
        found["commits"] = [
            get("CI_MERGE_REQUEST_TARGET_BRANCH_SHA"),
            get("CI_MERGE_REQUEST_DIFF_BASE_SHA"),
        ]
        found["branch"] = get("CI_MERGE_REQUEST_TARGET_BRANCH_NAME")
        found["head"] = get("CI_MERGE_REQUEST_SOURCE_BRANCH_SHA") or get("CI_COMMIT_SHA")
        found["fork"] = not project or get("CI_MERGE_REQUEST_SOURCE_PROJECT_PATH") != project
    else:
        found["event"] = "push" if get("CI_PIPELINE_SOURCE") == "push" else "manual"
        found["commits"] = [get("CI_COMMIT_BEFORE_SHA")]
        found["head"] = get("CI_COMMIT_SHA")
    return found


def buildkite(env):
    """The run as Buildkite describes it."""
    get = env.get
    origin = repo_url(get("BUILDKITE_REPO", ""))
    number = get("BUILDKITE_PULL_REQUEST")
    number = None if number == "false" else number
    found = {
        "repo": origin and origin[1],
        "pr": number,
        "head": get("BUILDKITE_COMMIT"),
        "branch": get("BUILDKITE_PIPELINE_DEFAULT_BRANCH"),
        "commits": [],
        "fork": False,
        "event": "manual",
    }
    if get("BUILDKITE_MERGE_QUEUE_BASE_COMMIT"):
        found["event"] = "merge_group"
        found["commits"] = [get("BUILDKITE_MERGE_QUEUE_BASE_COMMIT")]
        found["branch"] = get("BUILDKITE_MERGE_QUEUE_BASE_BRANCH")
    elif number:
        found["event"] = "pull_request"
        found["branch"] = get("BUILDKITE_PULL_REQUEST_BASE_BRANCH")
        theirs = repo_url(get("BUILDKITE_PULL_REQUEST_REPO", ""))
        found["fork"] = origin is None or theirs != origin
    elif get("BUILDKITE_SOURCE") == "webhook":
        found["event"] = "push"
    return found


def settings(args, env):
    """The flags over VERIFY_* over the CI's variables."""
    if env.get("GITLAB_CI") == "true":
        found = gitlab(env)
    elif env.get("BUILDKITE") == "true":
        found = buildkite(env)
    else:
        found = {"commits": [], "fork": False}

    def pick(name, default=None):
        flag = getattr(args, name)
        if flag is not None:
            return flag
        return env.get("VERIFY_" + name.upper()) or found.get(name) or default

    values = {name: pick(name) for name in ("base", "head", "report")}
    values.update(
        mode=pick("mode", "learn"),
        sample=pick("sample", "5"),
        event=pick("event", "manual"),
        repo=pick("repo", ""),
        pr=pick("pr"),
        private=pick("private"),
        server=pick("server", ""),
        yonk=pick("yonk", "yonk"),
        fork=found["fork"],
        commits=found["commits"],
        branch=found.get("branch"),
    )
    if not re.fullmatch(r"[a-z_]{1,50}", values["event"]):
        verify.warn("`event` must be a-z and `_`; taking it as `manual`")
        values["event"] = "manual"
    return values


def old_report(path):
    """Whether `path` is a report of an earlier run, which may be removed."""
    try:
        with open(path, encoding="utf-8") as fh:
            return verify.dig(json.load(fh), "schema") == "yonk/verify-learn"
    except (OSError, ValueError, RecursionError):
        return False


def run(args, env):
    values = settings(args, env)
    event = values["event"]
    wanted = values["report"] and os.path.abspath(values["report"])
    if wanted and old_report(wanted):
        # Nothing stale to read, and no change for the selection to see.
        os.remove(wanted)

    base, sha, mode = None, None, "learn"
    try:
        if values["base"] is not None:
            candidates = [values["base"]] if values["base"] else []
        else:
            candidates = verify.base_candidates(event, values["commits"], values["branch"])
        base = verify.find_base(candidates)
        given = values["head"] or "HEAD"
        if not given.startswith("-"):
            sha = verify.git("rev-parse", "--verify", "--quiet", given + "^{commit}")
        doubt = None
        if base is None:
            doubt = "there is no commit to compare with"
        elif sha is None or verify.git("merge-base", "--is-ancestor", sha, "HEAD") is None:
            doubt = "the head commit is not what is checked out"
            sha = None
            verify.warn(doubt + "; running every test")
        mode = verify.choose_mode(
            event,
            values["mode"],
            values["sample"],
            sha,
            values["server"],
            env.get("VERIFY_TOKEN", ""),
            values["repo"],
            values["fork"],
            doubt,
        )
    except Exception as e:  # learn
        verify.warn("could not choose the mode (%s); running every test" % type(e).__name__)

    # Outside the repository, where it would count as a change.
    folder = tempfile.mkdtemp(prefix="yonk-verify-")
    report = os.path.join(folder, "report.json")
    code, mode, skipped = verify.run_tests(values["yonk"], mode, base, report, env)
    if not os.path.isfile(report):
        shutil.rmtree(folder, ignore_errors=True)
        return code

    if values["server"].strip() and not values["fork"]:
        try:
            upload(values, env, report, sha, skipped)
        except Exception as e:  # the tests decide the exit status
            verify.warn("could not send the report (%s)" % type(e).__name__)
    if wanted:
        try:
            shutil.move(report, wanted)
            shutil.rmtree(folder, ignore_errors=True)
            report = wanted
        except OSError as e:
            verify.warn("could not write the report to `--report` (%s)" % type(e).__name__)
    verify.say("report: " + report)
    return code


def upload(values, env, report, sha, skipped):
    if values["event"] != "pull_request" or sha is None:
        sha = verify.git("rev-parse", "HEAD")
    ours = {
        "repo": values["repo"],
        "commit": sha or "",
        "event": values["event"],
        "tests_skipped": skipped,
    }
    if values["pr"] and re.fullmatch(r"[1-9][0-9]{0,17}", values["pr"]):
        ours["pr"] = int(values["pr"])
    if values["private"] in ("true", "false"):  # never guessed
        ours["private"] = values["private"] == "true"
    verify.send_report(values["server"], env.get("VERIFY_TOKEN", ""), report, ours)


def main(argv):
    verify.annotate = False
    args = parser().parse_args(argv)
    try:
        return run(args, os.environ)
    except OSError as e:
        verify.error("could not run `yonk verify` (%s)" % type(e).__name__)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
