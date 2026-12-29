def make_counter(start):
    count = start

    def step():
        nonlocal count
        count += 2
        return count

    return step
