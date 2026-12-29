from . import compat3


def labelled(obj):
    # Calls another file's lookup as an attribute of its module, with a
    # literal (bead yonk-awdz).
    return compat3._get4(obj, "label") is not None
