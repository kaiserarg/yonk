import json
import os
import sys


def config_dir():
    return os.path.expanduser("~/.app")


def debug(msg):
    print(msg, file=sys.stderr)


def load_config():
    with open(os.path.join(config_dir(), "config.json")) as f:
        return json.load(f)
