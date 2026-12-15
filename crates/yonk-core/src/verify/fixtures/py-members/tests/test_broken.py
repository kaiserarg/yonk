from pkg.broken import poke
from pkg.core import Ctx


def test_broken():
    assert poke(Ctx()) == "a"
