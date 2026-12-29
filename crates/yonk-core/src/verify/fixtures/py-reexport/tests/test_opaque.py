import pkg


def test_dynamic():
    # A name computed at run time: the whole package closure.
    name = "Core"
    assert getattr(pkg, name) is not None
