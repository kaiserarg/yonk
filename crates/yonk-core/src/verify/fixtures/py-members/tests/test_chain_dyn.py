from pkg.chain2 import _has2
from pkg.core import Ctx


def test_chain_dyn():
    which = "do" + "_go"
    assert _has2(Ctx(), which)
