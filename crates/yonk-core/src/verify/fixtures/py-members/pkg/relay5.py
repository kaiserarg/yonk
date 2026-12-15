import pkg.lookup5 as l5


def has5(obj, name):
    # Every call in this file passes a literal, but `test_relay_dyn`
    # passes a computed name.
    return l5._get5(obj, name) is not None


def labelled5(obj):
    return has5(obj, "label")
