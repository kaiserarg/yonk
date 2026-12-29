def total(items):
    s = 0  # running total
    for x in items:
        s += x
    count = len(items)
    print("items", count)
    return s
