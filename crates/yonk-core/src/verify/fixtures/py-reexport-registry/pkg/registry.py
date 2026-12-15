_ITEMS = {}


def register(name, item):
    _ITEMS[name] = item
    return item


def route(path):
    def deco(f):
        return register(path, f)

    return deco


def lookup(name):
    return _ITEMS[name]
