def keep(a):
    return a + 1


def body(a):
    return a * 3


def new_name(items):
    out = [s.strip() for s in items if s]
    return ",".join(out)


def sig(a, b=0):
    return a - 1


def fresh():
    return "hi"
