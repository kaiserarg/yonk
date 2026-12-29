from pkg.compat2 import _lookup as look
from pkg.core import Ctx


def test_alias():
    which = "do" + "_go"
    assert look(Ctx(), which)
