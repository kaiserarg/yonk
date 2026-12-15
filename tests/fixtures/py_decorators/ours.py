import functools


def add(a, b):
    return a + b


@functools.cache
def sub(a, b):
    return a - b
