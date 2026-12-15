"""Report helpers."""

import os
from pathlib import Path
import json


def report(p):
    return Path(os.fspath(p)).read_text()


def as_json(p):
    return json.loads(report(p))
