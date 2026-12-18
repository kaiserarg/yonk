"""Send edit scans asynchronously and deliver pending notes without blocking tools."""
import json
import os
import sys


def may_have_notes(cwd):
    # Avoid importing subprocess or starting git on the common empty path.
    root = os.path.abspath(cwd)
    while True:
        git = os.path.join(root, ".git")
        if os.path.exists(git):
            break
        parent = os.path.dirname(root)
        if parent == root:
            return False
        root = parent
    if os.path.isfile(git):
        with open(git) as f:
            prefix, _, path = f.readline().strip().partition(":")
        if prefix != "gitdir":
            return False
        git = os.path.join(root, path.strip())
        common = os.path.join(git, "commondir")
        if os.path.isfile(common):
            with open(common) as f:
                git = os.path.join(git, f.readline().strip())
    queue = os.path.join(git, "yonk", "headsup")
    if not os.path.isdir(queue):
        return False
    with os.scandir(queue) as entries:
        # Delivered notes remain on disk. Skip the CLI only when every
        # small queue is drained. Defer large or unfamiliar queues to Yonk.
        remaining = 65536
        for entry in entries:
            if not entry.name.endswith(".jsonl"):
                continue
            if not entry.is_file(follow_symlinks=False):
                return True
            with open(entry.path, "rb") as f:
                data = f.read(remaining + 1)
            remaining -= len(data)
            if remaining < 0:
                return True
            for line in data.splitlines():
                try:
                    if not isinstance(json.loads(line).get("delivered"), int):
                        return True
                except (ValueError, AttributeError):
                    return True
    return False


def send(payload, event, cwd, yonk):
    if payload.get("success") is False or payload.get("is_error"):
        return
    if event == "afterFileEdit":
        paths = [payload.get("file_path")]
    else:
        import importlib.util
        sys.dont_write_bytecode = True
        script = os.path.join(os.path.dirname(__file__), "yonk-radar.py")
        spec = importlib.util.spec_from_file_location("radar", script)
        radar = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(radar)
        paths = radar.edited_paths(payload)
    if not paths or not all(isinstance(p, str) and p for p in paths):
        return
    import subprocess
    child = subprocess.Popen(
        [yonk, "headsup", "scan", "--", *paths], cwd=cwd,
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL, start_new_session=True,
    )
    if os.getenv("YONK_HEADSUP_HOOK_SYNC") == "1":
        child.wait()


def main():
    if os.getenv("YONK_HEADSUP_HOOK", "").strip().lower() == "off":
        return
    payload = json.load(sys.stdin)
    event = payload.get("hook_event_name") or payload.get("hookEventName")
    cwd = (payload.get("cwd") or payload.get("workspaceRoot")
           or (payload.get("workspace_roots") or [os.getcwd()])[0])
    yonk = os.getenv("YONK_BIN") or "yonk"
    if event in ("PostToolUse", "post_tool_use", "afterFileEdit"):
        send(payload, event, cwd, yonk)
    elif event in ("PreToolUse", "UserPromptSubmit", "pre_tool_use", "preToolUse"):
        if not may_have_notes(cwd):
            return
        import subprocess
        result = subprocess.run(
            [yonk, "--budget", "1500", "headsup"], cwd=cwd, timeout=5,
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, text=True,
        )
        out = result.stdout.strip()
        if result.returncode or not out:
            return
        if event == "preToolUse":
            # PROVISIONAL Cursor response fields, pending a live capture.
            print(json.dumps({"permission": "allow", "agent_message": out}))
        else:
            print(json.dumps({"hookSpecificOutput": {
                "hookEventName": payload.get("hook_event_name", "PreToolUse"),
                "additionalContext": out,
            }}))


if __name__ == "__main__":
    try:
        main()
    except Exception:
        pass  # A hook failure must never interfere with the tool call.
