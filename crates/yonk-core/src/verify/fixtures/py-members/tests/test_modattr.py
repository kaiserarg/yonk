from pkg.core import Ctx
from pkg.modattr import labelled


def test_modattr():
    assert labelled(Ctx())
