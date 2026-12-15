import inspect

import pkg


def test_namespace_passed_along():
    # `pkg.Core` is named, but `pkg` itself is handed to code that may
    # read any of its names.
    assert pkg.Core is not None
    assert inspect.getmembers(pkg)
