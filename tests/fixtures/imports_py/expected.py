"""Report helpers."""

import os
from pathlib import Path
import json
import logging


def report(p):
    logging.info("report %s", p)
    return Path(os.fspath(p)).read_text()


def as_json(p):
    return json.loads(report(p))
