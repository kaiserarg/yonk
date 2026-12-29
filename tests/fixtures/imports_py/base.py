"""Report helpers."""

import os
from pathlib import Path


def report(p):
    return Path(os.fspath(p)).read_text()
