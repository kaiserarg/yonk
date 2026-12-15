from pkg.util import helper_a


class Table:
    def lookup(self):
        return helper_a()


def test_unrelated():
    # Mentions `lookup` and `find_root` but never reaches `Ctx`.
    assert Table().lookup() == "a"
    assert {"find_root": 1}["find_root"] == 1
