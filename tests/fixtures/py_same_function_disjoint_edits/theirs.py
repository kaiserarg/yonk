def total(items):
    s = 0
    for x in items:
        s += x
    count = len(items)
    log("items", count)
    return s
