import pkg


def test_mixed():
    # A re-exported name and one served by `__getattr__` together.
    assert pkg.Core().run() == 1
    assert pkg.OldKind.A.value == 1
