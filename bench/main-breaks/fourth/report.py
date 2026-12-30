#!/usr/bin/env python3
"""../report.py for the fourth sample: the same tables, from this directory's
data/ into this directory's README.md. Offline.

    python3 -I bench/main-breaks/fourth/report.py           write the tables
    python3 -I bench/main-breaks/fourth/report.py --check   exit 1 if they are not up to date
"""

import contextlib
import importlib.util
import io
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def wrap():
    """A fresh copy of the first sample's report.py, loaded as the third sample does."""
    spec = importlib.util.spec_from_file_location("mb4_third_report", os.path.join(HERE, "..", "third", "report.py"))
    third = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(third)
    return third.wrap()


def main(argv, root=HERE):
    # The first report names its own README when the tables are stale: name this one.
    err = io.StringIO()
    try:
        with contextlib.redirect_stderr(err):
            return wrap().main(argv, root=root)
    finally:
        sys.stderr.write(err.getvalue().replace("main-breaks/README.md", "main-breaks/fourth/README.md"))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
