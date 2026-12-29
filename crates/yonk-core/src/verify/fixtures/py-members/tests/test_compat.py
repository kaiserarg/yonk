from pkg.compat import is_labelled
from pkg.core import Ctx


def test_compat():
    assert is_labelled(Ctx())
