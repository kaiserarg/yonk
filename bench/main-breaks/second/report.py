#!/usr/bin/env python3
"""../report.py for the second sample: the same tables, from this directory's
data/ into this directory's README.md. Offline.

    python3 -I bench/main-breaks/second/report.py           write the tables
    python3 -I bench/main-breaks/second/report.py --check   exit 1 if they are not up to date
"""

import contextlib
import importlib.util
import io
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def wrap():
    """A fresh copy of the first sample's report.py."""
    spec = importlib.util.spec_from_file_location("mb2_report", os.path.join(HERE, "..", "report.py"))
    mod = importlib.util.module_from_spec(spec)
    sys.modules["mb2_report"] = mod
    spec.loader.exec_module(mod)
    return mod


def main(argv, root=HERE):
    # The first report names its own README when the tables are stale: name this one.
    err = io.StringIO()
    try:
        with contextlib.redirect_stderr(err):
            return wrap().main(argv, root=root)
    finally:
        sys.stderr.write(err.getvalue().replace("main-breaks/README.md", "main-breaks/second/README.md"))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
