from .lookup3 import _get3


def has3(obj, name):
    # Passes its own parameter on to another file's lookup: its callers,
    # here and in other files, decide (bead yonk-awdz).
    return _get3(obj, name) is not None
