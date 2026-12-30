#!/usr/bin/env python3
"""../third/collect.py for the fourth sample: the same commands, code and limit of
5,400 seconds for one `yonk check`, with this directory's repos.toml and data/.

    python3 -I bench/main-breaks/fourth/collect.py scan --work WORK --only REPO
"""

import importlib.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def wrap():
    """The third sample's wrapper, pointed at this directory."""
    spec = importlib.util.spec_from_file_location("mb4_third_collect", os.path.join(HERE, "..", "third", "collect.py"))
    third = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(third)
    # It finds ../second/collect.py from its HERE; `..` is the same from here.
    third.HERE = HERE
    return third.wrap()


if __name__ == "__main__":
    sys.exit(wrap().main(sys.argv[1:]))
