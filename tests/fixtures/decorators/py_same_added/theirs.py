import functools
import logging


@functools.cache
def load(path):
    with open(path) as f:
        return f.read()
