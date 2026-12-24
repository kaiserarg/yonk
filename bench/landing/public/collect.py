#!/usr/bin/env python3
"""Save the landing history of every repo in repos.toml to data/. Needs the network.

    GH_TOKEN=... python3 -I collect.py

One repo at a time: measure.py already sends requests in parallel, close to
GitHub's rate limit. A file that exists is skipped, so run it again after a
failure. Exits 1 if a repo could not be read.
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]

import measure  # noqa: E402
import report  # noqa: E402


def collect(root: Path = HERE) -> int:
    cfg = report.read_config(root)
    failed = []
    for r in cfg["repo"]:
        out = report.data_path(root, r["name"])
        if out.exists():
            print(f"{r['name']}: already saved", file=sys.stderr)
            continue
        out.parent.mkdir(exist_ok=True)
        print(f"{r['name']}: reading", file=sys.stderr)
        try:
            code = measure.main(["--repo", r["name"], "--since", str(cfg["since"]), "--until", str(cfg["until"]),
                                 "--workflow", r["workflow"], "--job-sample", str(cfg["job_sample"]),
                                 "--out", str(out)])
        except Exception as e:  # one repo's odd answer must not stop the others
            print(f"{r['name']}: {type(e).__name__}: {e}", file=sys.stderr)
            code = 1
        if code:
            failed.append(r["name"])
    if failed:
        print(f"not saved: {', '.join(failed)}", file=sys.stderr)
    return int(bool(failed))


if __name__ == "__main__":
    sys.exit(collect())
