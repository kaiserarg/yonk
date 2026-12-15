"""Report helpers."""

import os
from pathlib import Path
import logging


def report(p):
    logging.info("report %s", p)
    return Path(os.fspath(p)).read_text()
