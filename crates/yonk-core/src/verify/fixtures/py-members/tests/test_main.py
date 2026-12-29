from pkg.core import Cmd


def test_main():
    assert Cmd().main() == "b"
