def _get2(obj, attr):
    return getattr(obj, attr, None)


def _has2(obj, name):
    # Every call in this file passes a literal, but `test_chain_dyn` calls
    # `_has2` with a computed name.
    return _get2(obj, name) is not None


def describe2(obj):
    return _has2(obj, "label")
