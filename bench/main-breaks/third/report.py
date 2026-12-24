#!/usr/bin/env python3
"""../report.py for the third sample: the same tables, from this directory's
data/ into this directory's README.md. Offline.

    python3 -I bench/main-breaks/third/report.py           write the tables
    python3 -I bench/main-breaks/third/report.py --check   exit 1 if they are not up to date
"""

import contextlib
import importlib.util
import io
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def wrap():
    """A fresh copy of the first sample's report.py, loaded as the second sample does."""
    spec = importlib.util.spec_from_file_location("mb3_second_report", os.path.join(HERE, "..", "second", "report.py"))
    second = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(second)
    return second.wrap()


def main(argv, root=HERE):
    # The first report names its own README when the tables are stale: name this one.
    err = io.StringIO()
    try:
        with contextlib.redirect_stderr(err):
            return wrap().main(argv, root=root)
    finally:
        sys.stderr.write(err.getvalue().replace("main-breaks/README.md", "main-breaks/third/README.md"))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
