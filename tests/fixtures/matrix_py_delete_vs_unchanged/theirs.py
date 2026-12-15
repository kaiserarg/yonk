import math


def add(a, b):
    return math.fsum([a, b])


def scale(value, factor):
    result = value * factor
    return result


def negate(a):
    return -a
