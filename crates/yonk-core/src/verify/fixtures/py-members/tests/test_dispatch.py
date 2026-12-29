from pkg.core import Ctx
from pkg.dispatch import dispatch


def test_dispatch():
    assert dispatch(Ctx(), "go") == "i"
