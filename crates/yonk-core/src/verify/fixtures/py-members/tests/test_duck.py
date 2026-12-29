from pkg.core import Ctx
from pkg.helpers import run


def test_duck():
    assert run(Ctx()) == "b"
