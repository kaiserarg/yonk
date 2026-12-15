import pkg


def test_helper():
    # `pkg.types` is bound because `pkg/__init__.py` imports from it.
    assert pkg.types.helper() is not None
