import json


def first():
    return 9


def b():
    return 2


def a():
    return 1


def load(s):
    x = 1
    return json.loads(s)


def end():
    return 0


def dump(x):
    return json.dumps(x)
