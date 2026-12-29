from pkg.chain import _has, describe
from pkg.core import Ctx


def test_chain():
    # Another file calling the chain's entry with a literal.
    assert describe(Ctx()) and _has(Ctx(), "label")
