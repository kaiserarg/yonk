import pkg


def test_old_kind():
    # Served by `__getattr__`: not resolvable, so the whole closure.
    assert pkg.OldKind.A.value == 1
