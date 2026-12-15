from pkg.core import Ctx
from pkg.helpers import call


def test_str():
    # Leaves `name` to its literal default.
    assert call(Ctx()) == "b"
