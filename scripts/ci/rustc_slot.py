"""Run one big compile when the machine has a slot for it.

One build runs up to three big compiles at once (up to 4 GB each, about 9 GB together). A second
build beside it doesn't fit on a machine with 16 GB, so every cargo on the machine shares
YONK_RUSTC_SLOTS slots (3: a single build never waits). With little memory left, a compile also
waits until it is the only big one.

When the disk is nearly full, a compile leaves out its incremental cache, which is half of what a
build writes: a slower build is better than "No space left on device".

It never stops a build: after YONK_RUSTC_WAIT_MIN (20) minutes the compile runs anyway.
"""
import fcntl
import os
import signal
import subprocess
import sys
import tempfile
import time

FOLDER = os.environ.get("YONK_RUSTC_DIR") or os.path.join(tempfile.gettempdir(), "yonk-rustc-slots")
LOW_MB = int(os.environ.get("YONK_RUSTC_LOW_MB") or 4500)   # the biggest compile needs 4.1 GB
# A whole build without the caches writes 5 GB, and two can run at once.
LOW_DISK_MB = int(os.environ.get("YONK_RUSTC_LOW_DISK_MB") or 12000)


def free_mb() -> int:
    try:
        with open("/proc/meminfo") as f:
            return next(int(ln.split()[1]) // 1024 for ln in f if ln.startswith("MemAvailable"))
    except (OSError, StopIteration, ValueError):
        return 1 << 20   # not Linux: only the slots count


def without_cache(cmd: list[str], folder: str = ".") -> list[str]:
    """The compile without its incremental cache when the disk is nearly full, else as it was."""
    try:
        disk = os.statvfs(folder)
    except OSError:
        return cmd
    if disk.f_bavail * disk.f_frsize >= LOW_DISK_MB << 20:
        return cmd
    out: list[str] = []
    for a in cmd:
        if a.startswith("-Cincremental="):
            continue
        if a.startswith("incremental=") and out and out[-1] == "-C":
            out.pop()
            continue
        out.append(a)
    return out


def take(slots: int):
    """A free slot's lock file, or None. With little memory left, only when no other slot is taken."""
    held = []
    for i in range(slots):
        f = open(os.path.join(FOLDER, f"slot{i}"), "w")
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            held.append(f)
        except OSError:
            f.close()
    if not held or (len(held) < slots and free_mb() < LOW_MB):
        for f in held:
            f.close()
        return None
    for f in held[1:]:
        f.close()
    return held[0]


def wait_for_slot(slots: int, limit_s: float, sleep=time.sleep, clock=time.monotonic):
    end = clock() + limit_s
    gate = open(os.path.join(FOLDER, "gate"), "w")   # one at a time looks at the slots
    while True:
        fcntl.flock(gate, fcntl.LOCK_EX)
        slot = take(slots)
        fcntl.flock(gate, fcntl.LOCK_UN)
        if slot or clock() > end:
            return slot
        sleep(0.5)


def compile_it(cmd: list[str]) -> int:
    # cargo's jobserver comes as open file descriptors: pass them on.
    p = subprocess.Popen(cmd, close_fds=False)
    for s in (signal.SIGTERM, signal.SIGINT):
        signal.signal(s, lambda n, _: p.send_signal(n))
    return p.wait()


def main(cmd: list[str]) -> int:
    slot = None
    try:
        os.makedirs(FOLDER, exist_ok=True)
        slot = wait_for_slot(int(os.environ.get("YONK_RUSTC_SLOTS", "3")),
                             float(os.environ.get("YONK_RUSTC_WAIT_MIN", "20")) * 60)
    except (OSError, ValueError):
        pass   # no slots: compile as if this script weren't here
    rc = compile_it(without_cache(cmd))
    if slot:
        slot.close()
    if rc < 0:   # say the same thing to cargo: "signal: 9, SIGKILL: kill"
        signal.signal(-rc, signal.SIG_DFL) if -rc not in (signal.SIGKILL, signal.SIGSTOP) else None
        os.kill(os.getpid(), -rc)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
