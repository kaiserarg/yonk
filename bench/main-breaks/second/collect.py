#!/usr/bin/env python3
"""../collect.py for the second sample: the same commands and code, with this
directory's repos.toml and data/.

    python3 -I bench/main-breaks/second/collect.py scan --work WORK --only REPO
"""

import importlib.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def wrap():
    """A fresh copy of the first sample's collect.py that reads and writes here."""
    spec = importlib.util.spec_from_file_location("mb2_collect", os.path.join(HERE, "..", "collect.py"))
    mod = importlib.util.module_from_spec(spec)
    sys.modules["mb2_collect"] = mod
    spec.loader.exec_module(mod)
    mod.DATA = os.path.join(HERE, "data")
    mod.CONFIG = os.path.join(HERE, "repos.toml")
    # Both took the first sample's path as a default argument when they were defined.
    mod.config_hash.__defaults__ = mod.load_config.__defaults__ = (mod.CONFIG,)
    return mod


if __name__ == "__main__":
    sys.exit(wrap().main(sys.argv[1:]))
