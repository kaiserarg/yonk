#!/usr/bin/env python3
"""Pre-edit hook: run `yonk radar` on the file an agent is about to edit.

Reads a pre-tool-use hook payload (JSON) on stdin. When the tool is an edit or
write tool and another local worktree, branch or live claim already changed
the file, it prints what changed, where, and the suggested next step on stderr
and exits 2, which blocks the edit. Otherwise it exits 0.

Payloads (`PreToolUse`), with `cwd`; paths may be absolute or relative to `cwd`:
- Claude Code: `tool_name` plus `tool_input.file_path` (`Edit`, `MultiEdit`,
  `Write`) or `tool_input.notebook_path` (`NotebookEdit`).
- Codex: `tool_name` `apply_patch` plus the patch in `tool_input.command`; the
  files are the patch's `*** Add File:`, `*** Update File:`, `*** Delete File:`
  and `*** Move to:` lines. Hook format: https://developers.openai.com/codex/hooks
  (exit 2 with the reason on stderr blocks the call); patch grammar:
  https://github.com/openai/codex/blob/main/codex-rs/apply-patch/src/parser.rs
- Gemini CLI (`hook_event_name` `BeforeTool`): `tool_name` `write_file` or
  `replace` plus `tool_input.file_path`; any other tool falls through. Hook
  format: https://github.com/google-gemini/gemini-cli/blob/main/docs/hooks/reference.md
  (exit 2 blocks the call and hands stderr to the agent).
- Cursor (`preToolUse`, PROVISIONAL): see `CURSOR_EDIT_FIELDS` below. A Cursor
  payload whose tool or fields are not in that table falls through (exit 0).
- Grok Build (see the GROK_* table below): camelCase `toolName` and
  `toolInput` (Grok also sends snake_case copies), with `cwd` (or
  `workspaceRoot`) and `sessionId`; `search_replace`, `hashline_edit`,
  `write` and `edit` name the file, `apply_patch` carries a Codex patch. When
  it blocks, the hook also prints `{"decision": "deny", "reason": ...}` on
  stdout: Grok Build gives the model only that reason, clipped to 256
  characters, so it is a one-line summary pointing at `yonk radar <path>`.

Blocking is once per finding: the same edit retried against the same report
goes through, so an agent that has read the message (and coordinated, or
decided that its change does not overlap) is never stuck. Yonk merges edits to
different functions of one file cleanly, so the block is a heads-up, not a ban.

Environment:
  YONK_RADAR_HOOK  `once` (default), `always` (block every retry) or `off`.
  YONK_BIN         the yonk executable (default: `yonk` on PATH).

The hook fails open: a malformed payload, a file outside any git repository,
a missing `yonk` or a radar error never blocks an edit (a note goes to stderr).
Standard library only; Python 3.8+.
"""

import hashlib
import json
import os
import subprocess
import sys

EXIT_ALLOW = 0
EXIT_BLOCK = 2
# Edit and write tools whose input names the file they change.
EDIT_TOOLS = {"Edit", "MultiEdit", "Write", "NotebookEdit"}
PATH_KEYS = ("file_path", "notebook_path")
# Codex's edit tool: its input is a patch naming the files it changes.
PATCH_TOOL = "apply_patch"
PATCH_FILE_MARKERS = ("*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: ")
# Gemini CLI `BeforeTool` hooks: its two file-writing tools, which both name the
# file in `tool_input.file_path`. Keep in step with the matcher in
# integrations/gemini-cli/hooks/settings.json.
GEMINI_EVENT = "BeforeTool"
GEMINI_EDIT_TOOLS = {"write_file", "replace"}
# Cursor `preToolUse` hooks (https://cursor.com/docs/agent/hooks): the event
# name is camelCase `preToolUse` and every payload carries `cursor_version`;
# matcher tool names include `Write` and `Delete`; `cwd` and `workspace_roots`
# locate the project; exit 2 denies the call, like `permission: "deny"` on
# stdout. The docs do NOT list the `tool_input` fields of a file edit, so this
# table is PROVISIONAL, the best-known shape until Cursor documents it (bead
# yonk-cs6): `Write` carries `tool_input.file_path` (and `content`) per a
# Cursor staff reply at https://forum.cursor.com/t/pretooluse-hook-updated-input-silently-discarded-for-write-tool-file-creation-edit/165962;
# `Delete` is assumed to name its file the same way. Tool name -> the
# `tool_input` keys that name the file. Keep in step with the table in
# integrations/cursor/README.md.
CURSOR_EVENT = "preToolUse"
CURSOR_EDIT_FIELDS = {
    "Write": ("file_path",),
    "Delete": ("file_path",),
}
# Grok Build (https://docs.grok.com/build/features/hooks; the public page gives
# the camelCase envelope, exit 2 / `{"decision": "deny"}` to deny, but no
# payload example or tool names). Confirmed in Grok Build's source and its
# bundled hook guide (github.com/xai-org/grok-build at 2bdd1d6a, 2026-09-29;
# bead yonk-fd4k):
# - crates/codegen/xai-grok-pager/docs/user-guide/10-hooks.md: example payload
#   with `"hookEventName": "pre_tool_use"` AND `"hook_event_name": "PreToolUse"`.
# - crates/codegen/xai-grok-hooks/src/event.rs (`SNAKE_CASE_ALIASES`): every
#   payload also carries snake_case copies `tool_name`, `tool_input`,
#   `session_id`, `tool_use_id`, so a Grok payload is told apart by `toolName`
#   (or `hookEventName`), never by a missing `tool_name`. `toolInput` is the
#   model's raw arguments; over 128 KiB it becomes the JSON text cut short plus
#   " [truncated]", with `toolInputTruncated: true` (`truncate_payload`).
# - crates/codegen/xai-grok-tools/src/tool_taxonomy.rs (`WRITING_TOOL_WIRE_NAMES`)
#   and the tools' input structs: `search_replace` and `hashline_edit`
#   (`file_path`), `write` (`file_path`), `edit` (`filePath`, camelCase) and
#   `apply_patch` (Codex patch text in `patch`, not `command`).
# - crates/codegen/xai-grok-hooks/src/runner/command.rs, runner/mod.rs and
#   event.rs (`MAX_REASON_CHARS`): a deny's `reason` (else the FIRST stderr
#   line) is clipped to 256 characters and handed to the model as the tool
#   result "Hook denied: <reason>"; the rest of stderr only reaches Grok's log.
#   So the Grok answer is a one-line summary that fits (`grok_reason`).
# Tool name -> `toolInput` keys that name the file. Keep in step with the
# matcher in integrations/grok-build/hooks/yonk.json and the README table.
GROK_EDIT_FIELDS = {
    "search_replace": ("file_path",),
    "hashline_edit": ("file_path",),
    "write": ("file_path",),
    "edit": ("filePath",),
}
GROK_PATCH_TOOL = "apply_patch"
GROK_PATCH_KEY = "patch"
GROK_EVENT = "pre_tool_use"
# Grok Build clips a deny reason to this many characters.
GROK_REASON_MAX = 256
RADAR_TIMEOUT_SECS = 20
# Lines of the other branch's version shown per hit.
THEIRS_LINES = 12
# Fingerprints remembered per worktree for `once` mode.
SEEN_MAX = 200
MAIN_BRANCHES = {"main", "master", "trunk", "develop"}


def note(msg):
    sys.stderr.write("yonk radar hook: %s\n" % msg)


def edited_paths(payload):
    """Paths the tool call will change, or [] when it is not an edit."""
    if not isinstance(payload, dict):
        return []
    if is_cursor(payload):
        return cursor_paths(payload)
    if is_grok(payload):
        return grok_paths(payload)
    if payload.get("hook_event_name") == GEMINI_EVENT:
        return gemini_paths(payload)
    tool = payload.get("tool_name")
    if tool == PATCH_TOOL:
        return patch_paths(payload.get("tool_input"))
    if tool not in EDIT_TOOLS:
        return []
    tool_input = payload.get("tool_input")
    if not isinstance(tool_input, dict):
        return []
    out = []
    for key in PATH_KEYS:
        value = tool_input.get(key)
        if isinstance(value, str) and value:
            out.append(value)
    return out


def gemini_paths(payload):
    """The file a Gemini CLI tool call changes; [] for anything else."""
    tool = payload.get("tool_name")
    tool_input = payload.get("tool_input")
    if not isinstance(tool, str) or tool not in GEMINI_EDIT_TOOLS or not isinstance(tool_input, dict):
        return []
    value = tool_input.get("file_path")
    return [value] if isinstance(value, str) and value else []


def is_cursor(payload):
    """Whether `payload` comes from Cursor's `preToolUse` hook."""
    return payload.get("hook_event_name") == CURSOR_EVENT or "cursor_version" in payload


def cursor_paths(payload):
    """Files a Cursor tool call changes, per `CURSOR_EDIT_FIELDS`; [] otherwise."""
    keys = CURSOR_EDIT_FIELDS.get(payload.get("tool_name"))
    tool_input = payload.get("tool_input")
    if not keys or not isinstance(tool_input, dict):
        return []
    out = []
    for key in keys:
        value = tool_input.get(key)
        if isinstance(value, str) and value and value not in out:
            out.append(value)
    return out


def is_grok(payload):
    """Whether `payload` comes from Grok Build: its camelCase `toolName` or
    `hookEventName`. Grok also sends snake_case copies (`tool_name`, ...), so
    the snake keys say nothing either way."""
    return isinstance(payload, dict) and (
        "toolName" in payload or payload.get("hookEventName") == GROK_EVENT
    )


def grok_paths(payload):
    """Paths a Grok Build edit changes, or [] for anything else."""
    tool = payload.get("toolName")
    if not isinstance(tool, str):
        return []
    tool_input = payload.get("toolInput")
    if isinstance(tool_input, str):
        # Over 128 KiB Grok sends the input's JSON text, cut short.
        return truncated_paths(tool, tool_input)
    if not isinstance(tool_input, dict):
        return []
    if tool == GROK_PATCH_TOOL:
        return patch_paths(tool_input.get(GROK_PATCH_KEY))
    keys = GROK_EDIT_FIELDS.get(tool)
    if keys is None and tool in EDIT_TOOLS:
        keys = PATH_KEYS  # a Claude Code tool name, should Grok ever send one
    if keys is None:
        return []
    out = []
    for key in keys:
        value = tool_input.get(key)
        if isinstance(value, str) and value and value not in out:
            out.append(value)
    return out


def truncated_paths(tool, text):
    """Paths named in `text`, a `toolInput` Grok cut short to JSON text.

    Only complete string values are used; a key is only matched as a key,
    since a quote inside a JSON string value is always escaped."""
    if tool == GROK_PATCH_TOOL:
        patch, complete = json_string_after(text, GROK_PATCH_KEY)
        if patch is None:
            return []
        if not complete:
            # The last line may be a header cut mid-path: drop it.
            patch = patch.rsplit("\n", 1)[0] if "\n" in patch else ""
        return patch_paths(patch)
    keys = GROK_EDIT_FIELDS.get(tool)
    if keys is None:
        return []
    out = []
    for key in keys:
        value, complete = json_string_after(text, key)
        if complete and value and value not in out:
            out.append(value)
    return out


def json_string_after(text, key):
    """(decoded value, complete) of the first `"key": "..."` in JSON `text`,
    which may be cut short; (None, False) when the key is not there."""
    needle = '"%s"' % key
    start = 0
    while True:
        i = text.find(needle, start)
        if i < 0:
            return None, False
        j = i + len(needle)
        while j < len(text) and text[j] in " \t\r\n":
            j += 1
        if text[j:j + 1] != ":":
            start = i + 1
            continue
        j += 1
        while j < len(text) and text[j] in " \t\r\n":
            j += 1
        if text[j:j + 1] != '"':
            return None, False
        return decode_json_string(text, j + 1)


ESCAPES = {'"': '"', "\\": "\\", "/": "/", "b": "\b", "f": "\f", "n": "\n", "r": "\r", "t": "\t"}


def decode_json_string(text, i):
    """(decoded, complete) of the JSON string body starting at `text[i]`."""
    out = []
    n = len(text)
    while i < n:
        c = text[i]
        if c == '"':
            return "".join(out), True
        if c != "\\":
            out.append(c)
            i += 1
            continue
        if i + 1 >= n:
            break
        e = text[i + 1]
        if e == "u":
            digits = text[i + 2:i + 6]
            if len(digits) < 4:
                break
            try:
                out.append(chr(int(digits, 16)))
            except ValueError:
                break
            i += 6
            continue
        if e not in ESCAPES:
            break
        out.append(ESCAPES[e])
        i += 2
    return "".join(out), False


def grok_reason(findings):
    """One line for Grok Build's deny `reason`, within `GROK_REASON_MAX`.

    `findings` is [(repo-relative path, radar report)]. Grok keeps only that
    many characters of a reason, so it names the first change per file and
    the command that prints the full report."""
    parts = []
    for rel, report in findings:
        hits = [h for h in report.get("hits", []) if isinstance(h, dict)]
        part = "%s: %s" % (rel, describe(hits[0]) if hits else "changed")
        if len(hits) > 1:
            part += " (+%d more)" % (len(hits) - 1)
        parts.append(part)
    head = "yonk radar: changed elsewhere, coordinate first. "
    tail = ". Run `yonk radar %s` for the details and next step; retry if your edit does not overlap."
    if len(head) + len(tail % findings[0][0]) + 40 > GROK_REASON_MAX:
        tail = tail % "<file>"  # a long path: keep room for the summary
    else:
        tail = tail % findings[0][0]
    body = "; ".join(parts)
    room = GROK_REASON_MAX - len(head) - len(tail)
    if len(body) > room:
        body = body[:max(room - 3, 0)] + "..."
    return (head + body + tail)[:GROK_REASON_MAX]


def payload_cwd(payload):
    """The directory relative paths in `payload` start from."""
    cwd = payload_str(payload, "cwd", "workspaceRoot")  # workspaceRoot: Grok Build
    if cwd:
        return cwd
    # Cursor: the first workspace root (project hooks also run from it).
    roots = payload.get("workspace_roots")
    if isinstance(roots, list) and roots and isinstance(roots[0], str) and roots[0]:
        return roots[0]
    return os.getcwd()


def payload_str(payload, *keys):
    """The first non-empty string among `payload[key]`, or None."""
    for key in keys:
        value = payload.get(key)
        if isinstance(value, str) and value:
            return value
    return None


def patch_paths(tool_input):
    """Files an `apply_patch` call changes, in patch order, without repeats."""
    patch = tool_input.get("command") if isinstance(tool_input, dict) else tool_input
    if not isinstance(patch, str):
        return []
    out = []
    for line in patch.splitlines():
        # A marker in an added or removed line is file content, not a header.
        # Codex accepts whitespace around markers, so other lines are
        # stripped (a marker in a context line costs one extra radar check).
        if line[:1] in ("+", "-"):
            continue
        line = line.strip()
        for marker in PATCH_FILE_MARKERS:
            if line.startswith(marker):
                path = line[len(marker):].strip()
                if path and path not in out:
                    out.append(path)
    return out


def git_dirs(start):
    """(toplevel, absolute git dir) of the repository containing `start`."""
    try:
        res = subprocess.run(
            ["git", "-C", start, "rev-parse", "--show-toplevel", "--absolute-git-dir"],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=RADAR_TIMEOUT_SECS,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    lines = res.stdout.decode("utf-8", "replace").splitlines()
    if res.returncode != 0 or len(lines) < 2:
        return None
    return lines[0], lines[1]


def existing_dir(path):
    """Closest existing directory at or above `path`."""
    d = path
    while d and not os.path.isdir(d):
        parent = os.path.dirname(d)
        if parent == d:
            return None
        d = parent
    return d or None


def repo_relative(top, path):
    """`path` relative to `top` with `/` separators, or None if outside."""
    # Resolve symlinks on the directory part only: the file may not exist yet.
    real = os.path.join(os.path.realpath(os.path.dirname(path)), os.path.basename(path))
    rel = os.path.relpath(real, os.path.realpath(top))
    if rel == "." or rel == ".." or rel.startswith(".." + os.sep) or os.path.isabs(rel):
        return None
    return rel.replace(os.sep, "/")


def run_radar(top, rel):
    """(exit code, parsed JSON report) or None when radar could not run."""
    yonk = os.environ.get("YONK_BIN") or "yonk"
    try:
        res = subprocess.run(
            [yonk, "radar", "--json", rel],
            cwd=top,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=RADAR_TIMEOUT_SECS,
        )
    except FileNotFoundError:
        note("`%s` not found; install Yonk to get pre-edit radar checks" % yonk)
        return None
    except (OSError, subprocess.SubprocessError) as err:
        note("could not run yonk radar: %s" % err)
        return None
    if res.returncode not in (0, 2):
        err = res.stderr.decode("utf-8", "replace").strip()
        note("yonk radar failed (exit %s): %s" % (res.returncode, err))
        return None
    try:
        report = json.loads(res.stdout.decode("utf-8", "replace"))
    except ValueError:
        note("yonk radar printed no JSON report")
        return None
    if not isinstance(report, dict):
        return None
    return res.returncode, report


def hit_target(hit):
    kind, entity = hit.get("kind"), hit.get("entity")
    if entity:
        return "%s %s" % (kind, entity) if kind else entity
    return "file %s" % hit.get("path", "?")


def describe(hit):
    """What changed and where, as `yonk radar` words it."""
    change = hit.get("change") or "changed"
    if change == "file":
        change = "changed"
    branch = hit.get("branch") or "?"
    place = "on %s" % branch
    if hit.get("worktree"):
        place += " (%s)" % hit["worktree"]
    pending = ", uncommitted" if hit.get("uncommitted") else ""
    return "%s %s %s by %s%s" % (change, hit_target(hit), place, hit.get("agent") or "?", pending)


def next_step(hit):
    """The suggested next step for one hit."""
    what = hit_target(hit)
    agent = hit.get("agent") or "the other agent"
    branch = hit.get("branch") or "the other branch"
    if hit.get("source") == "claim":
        return (
            "%s claimed %s: run `yonk who` and coordinate with them, or work on "
            "something else until the claim is released." % (agent, what)
        )
    if branch in MAIN_BRANCHES and not hit.get("uncommitted"):
        return (
            "%s already has a newer %s: merge it (`git merge %s`) or rebase onto it, "
            "then make your edit on top." % (branch, what, branch)
        )
    if hit.get("uncommitted"):
        return (
            "%s is editing %s right now (uncommitted): claim your target with "
            "`yonk claim` and coordinate before changing the same lines." % (agent, what)
        )
    return (
        "%s changed %s: if your edit overlaps, claim and coordinate with %s "
        "(`yonk who`, `yonk claim`), or wait until %s lands and merge main first."
        % (branch, what, agent, branch)
    )


def message(rel, report):
    hits = [h for h in report.get("hits", []) if isinstance(h, dict)]
    lines = ["yonk radar: %s is changed elsewhere; coordinate before editing." % rel, ""]
    for h in hits:
        lines.append("  " + describe(h))
        theirs = h.get("theirs")
        if isinstance(theirs, str) and theirs:
            body = theirs.splitlines()
            for line in body[:THEIRS_LINES]:
                lines.append("    | " + line)
            if len(body) > THEIRS_LINES:
                lines.append("    | ... (%d more lines)" % (len(body) - THEIRS_LINES))
    lines.append("")
    lines.append("Suggested next step:")
    steps = []
    for h in hits:
        s = next_step(h)
        if s not in steps:
            steps.append(s)
    lines.extend("  - " + s for s in steps)
    lines.append("")
    lines.append(
        "Yonk merges edits to different functions of one file cleanly. If your "
        "edit does not touch the code above, retry it and it will go through."
    )
    return "\n".join(lines) + "\n"


def fingerprint(session, rel, report):
    hits = []
    for h in report.get("hits", []):
        if isinstance(h, dict):
            hits.append(
                [h.get(k) for k in ("source", "branch", "entity", "kind", "change", "uncommitted", "theirs", "agent")]
            )
    blob = json.dumps([session, rel, sorted(hits, key=json.dumps)], sort_keys=True)
    return hashlib.sha256(blob.encode("utf-8")).hexdigest()


def seen_file(git_dir):
    return os.path.join(git_dir, "yonk", "radar-hook-seen")


def already_seen(git_dir, fp):
    try:
        with open(seen_file(git_dir), "r", encoding="utf-8") as f:
            return any(line.strip() == fp for line in f)
    except OSError:
        return False


def remember(git_dir, fp):
    path = seen_file(git_dir)
    try:
        os.makedirs(os.path.dirname(path), exist_ok=True)
        try:
            with open(path, "r", encoding="utf-8") as f:
                old = [l.strip() for l in f if l.strip()]
        except OSError:
            old = []
        keep = (old + [fp])[-SEEN_MAX:]
        with open(path, "w", encoding="utf-8") as f:
            f.write("\n".join(keep) + "\n")
    except OSError as err:
        note("could not record the finding: %s" % err)


def main():
    mode = (os.environ.get("YONK_RADAR_HOOK") or "once").strip().lower()
    if mode == "off":
        return EXIT_ALLOW
    try:
        payload = json.loads(sys.stdin.buffer.read().decode("utf-8", "replace"))
    except ValueError:
        note("payload is not JSON; allowing the edit")
        return EXIT_ALLOW
    paths = edited_paths(payload)
    if not paths:
        return EXIT_ALLOW
    cwd = payload_cwd(payload)
    session = payload_str(payload, "session_id", "sessionId", "conversation_id") or ""  # Grok, Cursor

    blocks = []
    findings = []
    for path in paths:
        path = os.path.normpath(os.path.join(cwd, path))
        start = existing_dir(os.path.dirname(path))
        if start is None:
            continue
        dirs = git_dirs(start)
        if dirs is None:
            continue
        top, git_dir = dirs
        rel = repo_relative(top, path)
        if rel is None:
            continue
        result = run_radar(top, rel)
        if result is None:
            continue
        code, report = result
        for w in report.get("warnings", []) or []:
            note("warning: %s" % w)
        if code != 2 or report.get("clear", True):
            continue
        fp = fingerprint(session, rel, report)
        if mode != "always" and already_seen(git_dir, fp):
            continue
        if mode != "always":
            remember(git_dir, fp)
        blocks.append(message(rel, report))
        findings.append((rel, report))

    if not blocks:
        return EXIT_ALLOW
    text = "\n".join(blocks)
    sys.stderr.write(text)
    if is_cursor(payload):
        # Cursor reads its answer from stdout; exit 2 alone also denies.
        sys.stdout.write(
            json.dumps(
                {
                    "permission": "deny",
                    "user_message": "yonk radar: the file is changed elsewhere; see the agent's message.",
                    "agent_message": text,
                }
            )
            + "\n"
        )
    elif is_grok(payload):
        # Grok Build hands the model only this reason, clipped to 256
        # characters; the full report above stays on stderr (Grok's log).
        sys.stdout.write(json.dumps({"decision": "deny", "reason": grok_reason(findings)}) + "\n")
    return EXIT_BLOCK


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as err:  # Fail open: a hook bug must never block edits.
        note("internal error, allowing the edit: %s" % err)
        sys.exit(EXIT_ALLOW)
