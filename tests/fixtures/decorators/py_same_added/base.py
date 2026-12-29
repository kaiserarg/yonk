import functools
import logging


def load(path):
    with open(path) as f:
        return f.read()
