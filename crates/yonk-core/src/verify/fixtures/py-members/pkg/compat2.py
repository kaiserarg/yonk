def _lookup(obj, attr):
    # Every call in this file passes a literal, but `test_alias` imports it
    # under another name and passes a computed one.
    return getattr(obj, attr, None)


def has_label(obj):
    return _lookup(obj, "label") is not None
