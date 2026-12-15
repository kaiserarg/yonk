from pkg import lookup


def test_lookup():
    assert lookup("json")(1) == "1"
