import functools
import logging


@functools.cache
@logging.traced
def load(path):
    with open(path) as f:
        return f.read()
