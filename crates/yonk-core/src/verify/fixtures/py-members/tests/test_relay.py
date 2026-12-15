from pkg.core import Ctx
from pkg.relay import has3


def test_relay():
    # A chain across files, called with a literal.
    assert has3(Ctx(), "label")
