from .registry import register


def _json(data):
    return str(data)


JSON = register("json", _json)
