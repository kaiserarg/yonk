import os
import shutil
import sys


def config_dir():
    return os.path.expanduser("~/.app")


def debug(msg):
    print(msg, file=sys.stderr)


def reset_config():
    shutil.rmtree(config_dir(), ignore_errors=True)
