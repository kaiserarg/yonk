import math


def add(a, b):
    return math.fsum([a, b])


def scale(value, factor):
    result = value * factor
    return result


def clamp(x, lo, hi):
    return min(max(x, lo), hi)


def negate(a):
    return -a
