from .registry import route


@route("/hello")
def hello():
    return "hi"
