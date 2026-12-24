#!/usr/bin/env python3
"""Run a command and record the peak memory of every `yonk bench` below it
(bead yonk-zpiqo). Linux only: it polls /proc, so it needs no /usr/bin/time.

    python3 -I bench/runs/peak_memory.py --out FILE [--interval SECONDS] -- CMD...

Exits with CMD's exit code (128 + N when signal N ended it) and writes FILE in
either case:

    {"command": [...], "exit_code": 0, "interval": 0.2, "processes": [
      {"tool": "yonk", "argv": [...], "cwd": "...", "peak_rss_kb": 1,
       "peak_tree_rss_kb": 1, "seconds": 1.0}, ...]}

There is one record per outermost `yonk bench` process; one started below
another counts in that one's tree. `tool` is `weave` when `--driver` names
weave-driver, else `yonk`.

- `peak_rss_kb`: the largest VmHWM of the process itself. The kernel keeps that
  high-water mark, so only growth after the last poll is missed.
- `peak_tree_rss_kb`: the largest sum of VmRSS over the process and its
  descendants (git, the drivers) in one poll. It counts shared pages once per
  process, and misses a child that lives between two polls.

Tests: python3 -m unittest discover -s bench/runs
"""

import argparse
import json
import os
import signal
import subprocess
import sys
import time

GONE = (FileNotFoundError, ProcessLookupError)


def read(pid, name):
    with open(f"/proc/{pid}/{name}", "rb") as f:
        return f.read()


def parse_stat(data):
    """(ppid, start time) of a /proc/PID/stat line. The command name may hold
    spaces and parentheses, so fields count from the last `)`."""
    fields = data[data.rindex(b")") + 1:].split()
    return int(fields[1]), int(fields[19])


def memory(pid):
    """(VmRSS, VmHWM) in kB, or None for a process that is gone or a zombie."""
    try:
        lines = dict(l.split(b":", 1) for l in read(pid, "status").splitlines() if b":" in l)
        return int(lines[b"VmRSS"].split()[0]), int(lines[b"VmHWM"].split()[0])
    except (*GONE, KeyError):
        return None


def snapshot():
    """({pid: start time}, {pid: [child pids]}) of the whole machine."""
    starts, children = {}, {}
    for d in os.listdir("/proc"):
        if d.isdigit():
            try:
                ppid, start = parse_stat(read(d, "stat"))
            except GONE:
                continue
            starts[int(d)] = start
            children.setdefault(ppid, []).append(int(d))
    return starts, children


def descendants(pid, children):
    """`pid` and everything below it, parents first."""
    found = [pid]
    for p in found:
        found += children.get(p, [])
    return found


def is_bench(argv):
    return len(argv) > 1 and os.path.basename(argv[0]) == "yonk" and argv[1] == "bench"


def tool_of(argv):
    driver = ""
    for i, a in enumerate(argv):
        if a == "--driver":
            driver = " ".join(argv[i + 1:i + 2])
        elif a.startswith("--driver="):
            driver = a
    return "weave" if "weave-driver" in driver else "yonk"


class Sampler:
    def __init__(self, root):
        self.root = root
        self.records = {}  # (pid, start time) -> record, in order of appearance

    def poll(self):
        now = time.monotonic()
        starts, children = snapshot()
        inside = set()  # already counted in an outer bench's tree
        for pid in descendants(self.root, children):
            if pid in inside or pid not in starts:
                continue
            key = (pid, starts[pid])
            if key not in self.records:
                try:
                    argv = read(pid, "cmdline").decode(errors="replace").split("\0")[:-1]
                    if not is_bench(argv):
                        continue
                    cwd = os.readlink(f"/proc/{pid}/cwd")
                except GONE:
                    continue
                self.records[key] = {"tool": tool_of(argv), "argv": argv, "cwd": cwd,
                                     "peak_rss_kb": 0, "peak_tree_rss_kb": 0, "seconds": 0.0, "first": now}
            rec = self.records[key]
            tree = descendants(pid, children)
            inside.update(tree)
            got = [memory(p) for p in tree]
            if got[0]:
                rec["peak_rss_kb"] = max(rec["peak_rss_kb"], got[0][1])
            rec["peak_tree_rss_kb"] = max(rec["peak_tree_rss_kb"], sum(m[0] for m in got if m))
            rec["seconds"] = round(now - rec["first"], 1)

    def report(self):
        return [{k: v for k, v in r.items() if k != "first"} for r in self.records.values()]


def run(cmd, out, interval):
    child = subprocess.Popen(cmd)
    # Pass a stop on to CMD, then still write what was seen.
    for s in (signal.SIGTERM, signal.SIGINT):
        signal.signal(s, lambda n, _: child.send_signal(n))
    sampler = Sampler(child.pid)
    while child.poll() is None:
        sampler.poll()
        time.sleep(interval)
    code = child.returncode if child.returncode >= 0 else 128 - child.returncode
    with open(out, "w", encoding="utf-8") as f:
        json.dump({"command": cmd, "exit_code": code, "interval": interval,
                   "processes": sampler.report()}, f, indent=1)
        f.write("\n")
    return code


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--out", required=True)
    ap.add_argument("--interval", type=float, default=0.2)
    ap.add_argument("cmd", nargs=argparse.REMAINDER, metavar="-- CMD")
    a = ap.parse_args(argv)
    cmd = a.cmd[1:] if a.cmd[:1] == ["--"] else a.cmd
    if not cmd:
        ap.error("no command given")
    return run(cmd, a.out, a.interval)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
