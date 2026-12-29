import os
import sys


def config_dir():
    return os.path.expanduser("~/.app")


def debug(msg):
    print(msg, file=sys.stderr)
