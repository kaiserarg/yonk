import math


def area(r):
    return round(math.pi * r * r, 2)


def report(shapes):
    return [area(s) for s in shapes]


def total(shapes):
    return sum(area(s) for s in shapes)


def unrelated():
    return "areas"
