def _get(obj, attr):
    return getattr(obj, attr, None)


def _has(obj, name):
    # Passes its own parameter on: its callers decide (bead yonk-8u2q).
    return _get(obj, name) is not None


def describe(obj):
    return _has(obj, "label")
