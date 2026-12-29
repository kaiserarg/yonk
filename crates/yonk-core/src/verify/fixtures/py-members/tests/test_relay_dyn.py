from pkg.core import Ctx
from pkg.relay5 import has5


def test_relay_dyn():
    which = "do" + "_go"
    assert has5(Ctx(), which)
