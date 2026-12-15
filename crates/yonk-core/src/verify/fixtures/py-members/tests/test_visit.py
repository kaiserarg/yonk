from pkg.core import Visitor


def test_visit():
    assert Visitor().visit("a") == "d"
