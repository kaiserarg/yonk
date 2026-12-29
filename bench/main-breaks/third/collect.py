#!/usr/bin/env python3
"""../collect.py for the third sample: the same commands and code, with this
directory's repos.toml and data/, and 5,400 seconds for one `yonk check` in place
of 600 (the limit of the first sample's second run).

    python3 -I bench/main-breaks/third/collect.py scan --work WORK --only REPO
"""

import importlib.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
TIMEOUT = 5400


def wrap():
    """The second sample's wrapper, pointed at this directory."""
    spec = importlib.util.spec_from_file_location("mb3_second_collect", os.path.join(HERE, "..", "second", "collect.py"))
    second = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(second)
    # It finds ../collect.py, repos.toml and data/ from its HERE; `..` is the same from here.
    second.HERE = HERE
    mod = second.wrap()
    mod.run_check.__defaults__ = (TIMEOUT,)
    return mod


if __name__ == "__main__":
    sys.exit(wrap().main(sys.argv[1:]))
