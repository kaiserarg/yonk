from pkg.core import Ctx


def test_fmt():
    assert "{0.label}".format(Ctx()) == "j"
