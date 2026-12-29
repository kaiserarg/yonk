from .registry import register


def json_plugin(data):
    return str(data)


register("json", json_plugin)
