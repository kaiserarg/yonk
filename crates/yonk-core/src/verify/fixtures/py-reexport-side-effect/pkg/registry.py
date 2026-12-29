_PLUGINS = {}


def register(name, plugin):
    _PLUGINS[name] = plugin


def lookup(name):
    return _PLUGINS[name]
