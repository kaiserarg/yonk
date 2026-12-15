def old_total(xs):
    t = 0
    for x in xs:
        t += x
    return t


def new_total(xs):
    return sum(xs)
