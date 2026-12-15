def keep(a):
    return a + 1


def body(a):
    return a * 2


def gone():
    print("bye")


def old_name(items):
    out = [s.strip() for s in items if s]
    return ",".join(out)


def sig(a):
    return a - 1
