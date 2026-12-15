from pkg import lookup


def test_route():
    # Registered by `@route` in `views.py`, which this test never names.
    assert lookup("/hello")() == "hi"


def test_json():
    # Registered by `JSON = register(...)` in `plugins.py`.
    assert lookup("json")(1) == "1"
