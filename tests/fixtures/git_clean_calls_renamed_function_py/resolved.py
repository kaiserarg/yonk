def read_text(path):
    with open(path) as f:
        return f.read()


def main(argv):
    return read_text(argv[1])


def size(xs):
    return len(xs)


def first(xs):
    return xs[0]


def reload(path):
    return load(path)
