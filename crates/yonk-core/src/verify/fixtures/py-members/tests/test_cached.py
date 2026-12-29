from pkg.core import Ctx


def test_cached():
    assert Ctx().obj is None
