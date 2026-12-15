import pkg


def test_attribute_use_still_narrows():
    value = pkg.Kind.A
    assert value is not None
