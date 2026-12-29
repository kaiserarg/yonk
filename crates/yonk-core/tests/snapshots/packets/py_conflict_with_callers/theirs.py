import math


def area(r):
    return math.pi * r ** 2


def report(shapes):
    return [area(s) for s in shapes]


def total(shapes):
    return sum(area(s) for s in shapes)


def unrelated():
    return "areas"
