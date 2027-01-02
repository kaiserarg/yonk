#!/usr/bin/env python3
"""Replay the C# merges of bench/csharp.toml, file by file (README.md has the results).

    python3 -I replay.py pick REPO.git NAME N    print bench/csharp.toml entries: the newest merges of a
                                                 blob-less bare clone, until N .cs files changed on both sides
    python3 -I replay.py files --work DIR --yonk YONK [--mergiraf PATH] [--weave PATH] > files.tsv
                                                 merge each of those files with every tool
    python3 -I replay.py check --work DIR --yonk YONK > findings.tsv
                                                 `yonk check --base ours --head theirs` on each merge
    python3 -I replay.py driver --work DIR --yonk YONK > driver.tsv
                                                 a real `git merge` of each with Yonk as its driver, after
                                                 `files` with the same --work: only there can Yonk read the
                                                 merge's other files

--work holds one full clone for each repo, <owner>-<name> (bench/run.sh makes the same ones in
WORK/repos). `files` keeps each file's versions and results in DIR/out for a reading by hand.
YONK is a build with `cargo build --release -p yonk`.
"""

import argparse
import concurrent.futures
import json
import os
import queue
import subprocess
import sys
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
CONFIG = os.path.join(HERE, "..", "..", "csharp.toml")
ZERO = "0" * 40
ENV = {**os.environ, "YONK_STATS": "0", "YONK_AGENT": "0"}


def git(repo, *args, ok=(0,)):
    p = subprocess.run(["git", "-C", repo, "-c", "core.quotepath=off", *args], capture_output=True)
    if p.returncode not in ok:
        raise SystemExit(f"git {' '.join(args)}: {p.stderr.decode(errors='replace').strip()}")
    return p


def changed(repo, base, side):
    """{path: (old blob, new blob)} of the .cs files that `side` changed since `base`. No renames."""
    out = {}
    for line in git(repo, "diff-tree", "-r", "--no-renames", base, side, "--").stdout.decode().splitlines():
        meta, path = line.split("\t", 1)
        if path.endswith(".cs"):
            out[path] = tuple(meta.split()[2:4])
    return out


def both_changed(ours, theirs):
    """[(path, base, ours, theirs)] of the files both sides changed or added, to different text."""
    return [
        (path, ours[path][0], ours[path][1], theirs[path][1])
        for path in sorted(ours.keys() & theirs.keys())
        if ours[path][1] != theirs[path][1] and ZERO not in (ours[path][1], theirs[path][1])
    ]


def kind(git_conflict, yonk_conflict, same_text):
    """How Yonk's result compares with git's."""
    if git_conflict or yonk_conflict:
        return {(1, 0): "removed", (0, 1): "added", (1, 1): "both"}[(int(git_conflict), int(yonk_conflict))]
    return "same" if same_text else "clean-diff"


def pick(repo, name, want):
    found = 0
    merges = git(repo, "rev-list", "--parents", "--min-parents=2", "--max-parents=2", "HEAD").stdout.decode()
    for merge, ours, theirs in map(str.split, merges.splitlines()):
        bases = git(repo, "merge-base", "--all", ours, theirs, ok=(0, 1)).stdout.decode().split()
        if len(bases) != 1 or bases[0] in (ours, theirs):
            continue
        files = both_changed(changed(repo, bases[0], ours), changed(repo, bases[0], theirs))
        if not files:
            continue
        print(f'[[merge]]\nrepo = "{name}"\nlang = "csharp"\nkind = "merge"\nmerge = "{merge}"\n'
              f'parents = ["{ours}", "{theirs}"]\nbase = "{bases[0]}"\n')
        found += len(files)
        if found >= want:
            return


def merge_files(work, entry, yonk, mergiraf, weave):
    """The rows of files.tsv for one merge."""
    repo = os.path.join(work, entry["repo"].replace("/", "-"))
    ours, theirs = entry["parents"]
    base, merge = entry["base"], entry["merge"]
    tree = git(repo, "-c", "merge.renames=false", "-c", "merge.conflictStyle=diff3", "merge-tree", "--write-tree",
               "-z", "--name-only", "--no-messages", f"--merge-base={base}", ours, theirs, ok=(0, 1))
    tree, *conflicted = tree.stdout.decode(errors="replace").split("\0")
    rows = []
    for i, (path, *blobs) in enumerate(both_changed(changed(repo, base, ours), changed(repo, base, theirs))):
        out = os.path.join(work, "out", entry["repo"].replace("/", "-"), f"{merge[:12]}-{i}")
        os.makedirs(out, exist_ok=True)
        text = {}
        for name, blob in zip(("base", "ours", "theirs"), blobs):
            text[name] = b"" if blob == ZERO else git(repo, "cat-file", "blob", blob).stdout
        text["git"] = git(repo, "cat-file", "blob", f"{tree}:{path}").stdout
        text["committed"] = git(repo, "cat-file", "blob", f"{merge}:{path}", ok=(0, 128)).stdout
        for name, data in text.items():
            with open(os.path.join(out, name), "wb") as f:
                f.write(data)

        def run(*cmd):
            return subprocess.run(cmd, cwd=out, capture_output=True, env=ENV, timeout=600).returncode

        y = run(yonk, "merge", "--marker-size", "7", "--conflict-style", "diff3", "-o", "yonk",
                "base", "ours", "theirs", path)
        m = run(mergiraf, "merge", "base", "ours", "theirs", "-p", path, "-o", "mergiraf",
                "--timeout", "60000") if mergiraf else ""
        if weave:  # It writes the result over ours.
            with open(os.path.join(out, "weave"), "wb") as f:
                f.write(text["ours"])
        w = run(weave, "base", "weave", "theirs", "7", path) if weave else ""
        with open(os.path.join(out, "yonk"), "rb") as f:
            result = f.read()
        g = path in conflicted
        rows.append((entry["repo"], merge[:12], path, int(g), y, m, w, kind(g, y == 1, result == text["git"]),
                     int(result == text["committed"]), int(text["git"] == text["committed"])))
    return rows


def check(work, entry, yonk):
    """The rows of findings.tsv for one merge."""
    repo = os.path.join(work, entry["repo"].replace("/", "-"))
    ours, theirs = entry["parents"]
    p = subprocess.run([yonk, "check", "-C", repo, "--base", ours, "--head", theirs, "--format", "json"],
                       capture_output=True, env=ENV, timeout=1800)
    if p.returncode not in (0, 2):
        return [(entry["repo"], entry["merge"][:12], "", "", "error", p.stderr.decode(errors="replace")[-200:])]
    return [(entry["repo"], entry["merge"][:12], f["path"], f["line"], f["kind"], f["symbol"])
            for f in json.loads(p.stdout)["findings"]]


def merge_repo(work, entry, slot, yonk):
    """An empty repository for the merges of one job: the clone's objects, no files, every .cs to Yonk."""
    name = entry["repo"].replace("/", "-")
    repo = os.path.join(work, "driver", f"{name}-{slot}")
    if not os.path.isdir(repo):
        subprocess.run(["git", "init", "-q", repo], check=True)
        for path, text in [("objects/info/alternates", os.path.join(work, name, "objects")),
                           ("info/attributes", "*.cs merge=yonk"), ("info/sparse-checkout", "/.none")]:
            os.makedirs(os.path.dirname(os.path.join(repo, ".git", path)), exist_ok=True)
            with open(os.path.join(repo, ".git", path), "w") as f:
                f.write(text + "\n")
        for key, value in [("core.sparseCheckout", "true"), ("core.autocrlf", "false"), ("gc.auto", "0"),
                           ("merge.conflictStyle", "diff3"), ("user.name", "replay"), ("user.email", "replay@example.invalid"),
                           ("merge.yonk.driver", f"'{yonk}' merge --marker-size %L %O %A %B %P --theirs-label=%Y")]:
            git(repo, "config", key, value)
    return repo


def merge_with_driver(work, entry, slot, yonk):
    """The rows of driver.tsv for one merge."""
    repo = merge_repo(work, entry, slot, yonk)
    ours, theirs = entry["parents"]
    base, merge = entry["base"], entry["merge"][:12]
    git(repo, "checkout", "-q", "-f", "--detach", ours)
    p = subprocess.run(["git", "-C", repo, "merge", "--no-commit", "--no-ff", theirs], capture_output=True, env=ENV)
    if p.returncode not in (0, 1):
        raise SystemExit(f"git merge {entry['repo']} {merge}: {p.stderr.decode(errors='replace')[-500:]}")
    unmerged = {line.split("\t", 1)[1] for line in git(repo, "ls-files", "-u", "-z").stdout.decode().split("\0") if line}
    rows = []
    for i, (path, *_) in enumerate(both_changed(changed(repo, base, ours), changed(repo, base, theirs))):
        out = os.path.join(work, "out", entry["repo"].replace("/", "-"), f"{merge}-{i}")
        conflict = path in unmerged
        if conflict:
            try:
                with open(os.path.join(repo, path), "rb") as f:
                    text = f.read()
            except FileNotFoundError:
                text = b""
        else:
            text = git(repo, "cat-file", "blob", f":{path}", ok=(0, 128)).stdout
        with open(os.path.join(out, "driver"), "wb") as f:
            f.write(text)
        with open(os.path.join(out, "yonk"), "rb") as f:
            alone = f.read()
        rows.append((entry["repo"], merge, path, int(conflict), int(text == alone) if not conflict else ""))
    return rows


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=("pick", "files", "check", "driver"))
    ap.add_argument("args", nargs="*")
    ap.add_argument("--work")
    ap.add_argument("--yonk")
    ap.add_argument("--mergiraf")
    ap.add_argument("--weave")
    ap.add_argument("--jobs", type=int, default=2)
    a = ap.parse_args()
    if a.command == "pick":
        return pick(a.args[0], a.args[1], int(a.args[2]))
    with open(CONFIG, "rb") as f:
        entries = tomllib.load(f)["merge"]
    work, yonk = os.path.abspath(a.work), os.path.abspath(a.yonk)
    if a.command == "files":
        print("repo", "merge", "path", "git", "yonk", "mergiraf", "weave", "kind", "yonk_as_committed", "git_as_committed",
              sep="\t")
        job = lambda e: merge_files(work, e, yonk, a.mergiraf, a.weave)
    elif a.command == "driver":
        print("repo", "merge", "path", "conflict", "text_as_alone", sep="\t")
        slots = queue.SimpleQueue()
        for slot in range(a.jobs):
            slots.put(slot)

        def job(entry):
            slot = slots.get()
            try:
                return merge_with_driver(work, entry, slot, yonk)
            finally:
                slots.put(slot)
    else:
        print("repo", "merge", "path", "line", "kind", "symbol", sep="\t")
        job = lambda e: check(work, e, yonk)
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        for rows in pool.map(job, entries):
            for row in rows:
                print(*row, sep="\t")
            sys.stdout.flush()


if __name__ == "__main__":
    main()
