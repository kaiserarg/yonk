from pkg.core import Ctx


def test_root():
    assert Ctx().find_root() == "a"
